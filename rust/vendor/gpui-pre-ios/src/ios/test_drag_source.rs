//! Markie patch, for UI tests only: a drag source inside the app.
//!
//! The iPad app runs full screen, so a UI test cannot put the Files app
//! beside it and drag a file across. With `GPUI_IOS_TEST_DRAG_SOURCE` set to
//! a file path, the window shows a small "Drag" tag on its right edge
//! that drags that file through a plain `NSItemProvider`, as another app
//! would. Dropping it on GPUI's view goes through the same drop interaction,
//! item loading and file-drop events as a drop from the Files app. Unset, as
//! in every real run, nothing is added.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSItemProvider, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    NSTextAlignment, UIColor, UIDragInteraction, UIDragInteractionDelegate, UIDragItem,
    UIDragSession, UILabel, UIView, UIViewAutoresizing,
};
use std::path::PathBuf;

pub(super) struct SourceState {
    path: PathBuf,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITestDragSource"]
    #[ivars = SourceState]
    pub(super) struct TestDragSource;

    unsafe impl NSObjectProtocol for TestDragSource {}

    unsafe impl UIDragInteractionDelegate for TestDragSource {
        #[unsafe(method_id(dragInteraction:itemsForBeginningSession:))]
        fn items(
            &self,
            _interaction: &UIDragInteraction,
            _session: &ProtocolObject<dyn UIDragSession>,
        ) -> Retained<NSArray<UIDragItem>> {
            self.items_impl()
        }
    }
);

impl TestDragSource {
    fn items_impl(&self) -> Retained<NSArray<UIDragItem>> {
        let mtm = MainThreadMarker::from(self);
        let path = &self.ivars().path;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let Some(provider) =
            (unsafe { NSItemProvider::initWithContentsOfURL(NSItemProvider::alloc(), Some(&url)) })
        else {
            return NSArray::new();
        };
        if let Some(name) = path.file_name() {
            provider.setSuggestedName(Some(&NSString::from_str(&name.to_string_lossy())));
        }
        let item = UIDragItem::initWithItemProvider(UIDragItem::alloc(mtm), &provider);
        NSArray::from_retained_slice(&[item])
    }
}

/// The tag and what keeps it alive.
pub(super) struct TestSource {
    _delegate: Retained<TestDragSource>,
    _interaction: Retained<UIDragInteraction>,
    _label: Retained<UILabel>,
}

pub(super) fn install_from_env(view: &UIView) -> Option<TestSource> {
    let path = PathBuf::from(std::env::var_os("GPUI_IOS_TEST_DRAG_SOURCE")?);
    let mtm = MainThreadMarker::from(view);
    let delegate = TestDragSource::alloc(mtm).set_ivars(SourceState { path });
    let delegate: Retained<TestDragSource> = unsafe { msg_send![super(delegate), init] };
    let bounds = view.bounds();
    let size = CGSize::new(120., 60.);
    let label = UILabel::initWithFrame(
        UILabel::alloc(mtm),
        CGRect::new(
            CGPoint::new(
                bounds.size.width - size.width - 24.,
                (bounds.size.height - size.height) / 2.,
            ),
            size,
        ),
    );
    label.setText(Some(&NSString::from_str("Drag")));
    label.setTextAlignment(NSTextAlignment::Center);
    label.setBackgroundColor(Some(&UIColor::systemYellowColor()));
    label.setUserInteractionEnabled(true);
    label.setAutoresizingMask(
        UIViewAutoresizing::FlexibleLeftMargin
            | UIViewAutoresizing::FlexibleTopMargin
            | UIViewAutoresizing::FlexibleBottomMargin,
    );
    let interaction = UIDragInteraction::initWithDelegate(
        UIDragInteraction::alloc(mtm),
        ProtocolObject::from_ref(&*delegate),
    );
    interaction.setEnabled(true);
    label.addInteraction(ProtocolObject::from_ref(&*interaction));
    view.addSubview(&label);
    Some(TestSource {
        _delegate: delegate,
        _interaction: interaction,
        _label: label,
    })
}
