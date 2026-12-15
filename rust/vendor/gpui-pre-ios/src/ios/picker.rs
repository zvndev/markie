//! Markie patch: the Files app picker for `prompt_for_paths` and
//! `prompt_for_new_path`.
//!
//! Open uses `UIDocumentPickerViewController` opening in place, so the paths
//! returned are the user's files, not copies. Each picked URL is security
//! scoped: access is started before the paths are returned and kept for the
//! rest of the app session. Storing bookmarks, so a file reopens after a
//! relaunch, is the caller's job.
//!
//! Save has no direct UIKit equivalent: iOS cannot hand out a path to a file
//! that does not exist yet. So a save first creates an empty placeholder with
//! the suggested name in the app's temporary folder, then presents the picker
//! for exporting that placeholder by moving it (not copying). The URL the
//! picker returns is the placeholder at its new home, with security-scoped
//! access started; the caller writes its bytes there, as on the Mac.

use super::security_scope;
use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::PathPromptOptions;
use gpui_apple::main_thread_marker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    UIDocumentPickerDelegate, UIDocumentPickerViewController, UIModalPresentationStyle,
    UIViewController,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeFolder, UTTypeItem};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// What a picker answers with.
enum Reply {
    Open(oneshot::Sender<Result<Option<Vec<PathBuf>>>>),
    Save {
        tx: oneshot::Sender<Result<Option<PathBuf>>>,
        /// The temporary folder holding the placeholder, removed when done.
        placeholder_dir: PathBuf,
    },
}

impl Reply {
    fn finish(self, urls: Option<&NSArray<NSURL>>) {
        let paths: Vec<PathBuf> = urls
            .map(|urls| {
                urls.iter()
                    .filter_map(|url| {
                        security_scope::hold(&url);
                        url_path(&url)
                    })
                    .collect()
            })
            .unwrap_or_default();
        match self {
            Reply::Open(tx) => {
                let answer = (!paths.is_empty()).then_some(paths);
                tx.send(Ok(answer)).ok();
            }
            Reply::Save {
                tx,
                placeholder_dir,
            } => {
                // On success the picker moved the placeholder out; on cancel it
                // is still here. Either way the folder is ours to remove.
                std::fs::remove_dir_all(&placeholder_dir).ok();
                tx.send(Ok(paths.into_iter().next())).ok();
            }
        }
    }
}

pub(super) struct PickerState {
    reply: RefCell<Option<Reply>>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIDocumentPickerDelegate"]
    #[ivars = PickerState]
    struct PickerDelegate;

    unsafe impl NSObjectProtocol for PickerDelegate {}

    unsafe impl UIDocumentPickerDelegate for PickerDelegate {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn did_pick(&self, _controller: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            if let Some(reply) = self.ivars().reply.take() {
                reply.finish(Some(urls));
            }
            release(self);
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn was_cancelled(&self, _controller: &UIDocumentPickerViewController) {
            if let Some(reply) = self.ivars().reply.take() {
                reply.finish(None);
            }
            release(self);
        }
    }
);

impl Drop for PickerState {
    fn drop(&mut self) {
        // A picker torn down without either callback still answers.
        if let Some(reply) = self.reply.get_mut().take() {
            reply.finish(None);
        }
    }
}

thread_local! {
    /// `UIDocumentPickerViewController.delegate` is weak: keep each delegate
    /// alive until its picker answers.
    static LIVE_DELEGATES: RefCell<Vec<Retained<PickerDelegate>>> = const { RefCell::new(Vec::new()) };
}

fn release(delegate: &PickerDelegate) {
    LIVE_DELEGATES.with(|live| {
        live.borrow_mut()
            .retain(|d| !std::ptr::eq(&**d as *const _, delegate as *const _))
    });
}

impl PickerDelegate {
    fn new(reply: Reply, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(PickerState {
            reply: RefCell::new(Some(reply)),
        });
        unsafe { msg_send![super(this), init] }
    }
}

fn url_path(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|path| PathBuf::from(path.to_string()))
}

fn present(
    presenter: Option<Retained<UIViewController>>,
    picker: &UIDocumentPickerViewController,
    reply: Reply,
    mtm: MainThreadMarker,
) {
    let Some(presenter) = presenter else {
        reply.finish(None);
        log::warn!("GPUI iOS: no view controller to present the Files picker from");
        return;
    };
    let delegate = PickerDelegate::new(reply, mtm);
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    picker.setModalPresentationStyle(UIModalPresentationStyle::FormSheet);
    LIVE_DELEGATES.with(|live| live.borrow_mut().push(delegate));
    presenter.presentViewController_animated_completion(picker, true, None);
}

/// The content types an open picker offers for GPUI's prompt options.
fn content_types(options: &PathPromptOptions) -> Retained<NSArray<UTType>> {
    let (files, folders) = match (options.files, options.directories) {
        (false, true) => (false, true),
        (true, true) => (true, true),
        // Neither asked for: offer files, as the Mac's open panel does.
        _ => (true, false),
    };
    let mut types: Vec<&UTType> = Vec::new();
    unsafe {
        if files {
            types.push(UTTypeItem);
        }
        if folders {
            types.push(UTTypeFolder);
        }
    }
    NSArray::from_slice(&types)
}

pub(super) fn prompt_for_paths(
    presenter: Option<Retained<UIViewController>>,
    options: PathPromptOptions,
) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
    let (tx, rx) = oneshot::channel();
    let Some(mtm) = main_thread_marker() else {
        tx.send(Err(anyhow!(
            "The Files picker must open on the main thread"
        )))
        .ok();
        return rx;
    };
    let types = content_types(&options);
    // `asCopy: false` opens the original documents in place.
    let picker = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
        UIDocumentPickerViewController::alloc(mtm),
        &types,
        false,
    );
    picker.setAllowsMultipleSelection(options.multiple);
    picker.setShouldShowFileExtensions(true);
    present(presenter, &picker, Reply::Open(tx), mtm);
    rx
}

pub(super) fn prompt_for_new_path(
    presenter: Option<Retained<UIViewController>>,
    directory: &Path,
    suggested_name: Option<&str>,
) -> oneshot::Receiver<Result<Option<PathBuf>>> {
    let (tx, rx) = oneshot::channel();
    let Some(mtm) = main_thread_marker() else {
        tx.send(Err(anyhow!(
            "The Files picker must open on the main thread"
        )))
        .ok();
        return rx;
    };
    let placeholder_dir = std::env::temp_dir()
        .join("GPUISave")
        .join(uuid::Uuid::new_v4().to_string());
    let placeholder = placeholder_dir.join(crate::files_support::safe_file_name(
        suggested_name,
        "Untitled",
    ));
    if let Err(error) = std::fs::create_dir_all(&placeholder_dir)
        .and_then(|()| std::fs::File::create(&placeholder).map(drop))
    {
        tx.send(Err(anyhow!("Could not prepare the file to save: {error}")))
            .ok();
        return rx;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(&placeholder.to_string_lossy()));
    // `asCopy: false` moves the placeholder, so nothing is left behind and the
    // destination is the file the caller writes.
    let picker = UIDocumentPickerViewController::initForExportingURLs_asCopy(
        UIDocumentPickerViewController::alloc(mtm),
        &NSArray::from_retained_slice(&[url]),
        false,
    );
    if directory.is_dir() {
        let directory_url = NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(&directory.to_string_lossy()),
            true,
        );
        picker.setDirectoryURL(Some(&directory_url));
    }
    picker.setShouldShowFileExtensions(true);
    present(
        presenter,
        &picker,
        Reply::Save {
            tx,
            placeholder_dir,
        },
        mtm,
    );
    rx
}
