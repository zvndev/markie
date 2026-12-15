//! Markie patch (lane G, ENG-9434), for UI tests only: a drop target inside
//! the app.
//!
//! The iPad app runs full screen, so a UI test cannot put Notes or Files
//! beside it and drag text or a file out of Markie. With
//! `GPUI_IOS_TEST_DROP_TARGET` set to a file path, the window shows a small
//! "Drop" tag on its right edge that takes any drop through a plain
//! `UIDropInteraction`, as another app would: it loads the first item's text
//! or file and writes what it got to that path (`text:` and the text, or
//! `file:` and the file's name and contents). Unset, as in every real run,
//! nothing is added.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use block2::RcBlock;
use objc2_foundation::{NSData, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    NSTextAlignment, UIColor, UIDragDropSession, UIDropInteraction, UIDropInteractionDelegate, UIDropOperation,
    UIDropProposal, UIDropSession, UILabel, UIView, UIViewAutoresizing,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeText};
use std::path::PathBuf;

pub(super) struct TargetState {
    path: PathBuf,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUITestDropTarget"]
    #[ivars = TargetState]
    pub(super) struct TestDropTarget;

    unsafe impl NSObjectProtocol for TestDropTarget {}

    unsafe impl UIDropInteractionDelegate for TestDropTarget {
        #[unsafe(method(dropInteraction:canHandleSession:))]
        fn can_handle(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) -> bool {
            true
        }

        #[unsafe(method_id(dropInteraction:sessionDidUpdate:))]
        fn session_did_update(
            &self,
            _interaction: &UIDropInteraction,
            _session: &ProtocolObject<dyn UIDropSession>,
        ) -> Retained<UIDropProposal> {
            let mtm = MainThreadMarker::from(self);
            UIDropProposal::initWithDropOperation(UIDropProposal::alloc(mtm), UIDropOperation::Copy)
        }

        #[unsafe(method(dropInteraction:performDrop:))]
        fn perform_drop(
            &self,
            _interaction: &UIDropInteraction,
            session: &ProtocolObject<dyn UIDropSession>,
        ) {
            self.perform_drop_impl(session)
        }
    }
);

impl TestDropTarget {
    fn perform_drop_impl(&self, session: &ProtocolObject<dyn UIDropSession>) {
        let out = self.ivars().path.clone();
        let Some(item) = session.items().firstObject() else {
            let _ = std::fs::write(&out, "empty:");
            return;
        };
        let provider = item.itemProvider();
        let name = provider.suggestedName().map(|name| name.to_string());
        let Some(type_id) = provider.registeredTypeIdentifiers().firstObject() else {
            let _ = std::fs::write(&out, "empty:");
            return;
        };
        let is_text = name.is_none()
            && UTType::typeWithIdentifier(&type_id)
                .is_some_and(|ty| ty.conformsToType(unsafe { UTTypeText }));
        if is_text {
            let block = RcBlock::new(move |data: *mut NSData, _error: *mut NSError| {
                let text = unsafe { data.as_ref() }
                    .map(|data| String::from_utf8_lossy(&data.to_vec()).into_owned())
                    .unwrap_or_default();
                let _ = std::fs::write(&out, format!("text:{text}"));
            });
            let _ = unsafe { provider.loadDataRepresentationForTypeIdentifier_completionHandler(&type_id, &block) };
            return;
        }
        let block = RcBlock::new(move |url: *mut NSURL, _error: *mut NSError| {
            let path = unsafe { url.as_ref() }
                .and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()));
            let contents = path
                .as_ref()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            let name = name.clone().unwrap_or_default();
            let _ = std::fs::write(&out, format!("file:{name}\n{contents}"));
        });
        let _ = unsafe { provider.loadFileRepresentationForTypeIdentifier_completionHandler(&type_id, &block) };
    }
}

/// The tag and what keeps it alive.
pub(super) struct TestTarget {
    _delegate: Retained<TestDropTarget>,
    _interaction: Retained<UIDropInteraction>,
    _label: Retained<UILabel>,
}

pub(super) fn install_from_env(view: &UIView) -> Option<TestTarget> {
    let path = PathBuf::from(std::env::var_os("GPUI_IOS_TEST_DROP_TARGET")?);
    let mtm = MainThreadMarker::from(view);
    let delegate = TestDropTarget::alloc(mtm).set_ivars(TargetState { path });
    let delegate: Retained<TestDropTarget> = unsafe { msg_send![super(delegate), init] };
    let bounds = view.bounds();
    let size = CGSize::new(120., 120.);
    let label = UILabel::initWithFrame(
        UILabel::alloc(mtm),
        CGRect::new(
            // Right edge, upper half: clear of the keyboard and of lane C's
            // and lane G's taps.
            CGPoint::new(bounds.size.width - size.width - 24., 560.),
            size,
        ),
    );
    label.setText(Some(&NSString::from_str("Drop")));
    label.setTextAlignment(NSTextAlignment::Center);
    label.setBackgroundColor(Some(&UIColor::systemGreenColor()));
    label.setUserInteractionEnabled(true);
    label.setAutoresizingMask(
        UIViewAutoresizing::FlexibleLeftMargin | UIViewAutoresizing::FlexibleBottomMargin,
    );
    let interaction = UIDropInteraction::initWithDelegate(
        UIDropInteraction::alloc(mtm),
        ProtocolObject::from_ref(&*delegate),
    );
    label.addInteraction(ProtocolObject::from_ref(&*interaction));
    view.addSubview(&label);
    Some(TestTarget {
        _delegate: delegate,
        _interaction: interaction,
        _label: label,
    })
}
