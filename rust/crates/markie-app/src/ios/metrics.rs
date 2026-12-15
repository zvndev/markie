//! Native crash and hang reports on iPad, from MetricKit.
//!
//! The Mac reads DiagnosticReports and samples hangs with `/usr/bin/sample`.
//! An iPad app can do neither. MetricKit hands the app its own crash and hang
//! diagnostics instead, at most once a day, and again on the next launch
//! through `pastDiagnosticPayloads`. Each payload's JSON goes to
//! `reports::metrickit_reports`, which builds scrubbed reports for the usual
//! pipeline (pending folder, Little Friend). A payload already handled is
//! remembered by its digest, so a past payload is never sent twice.
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{define_class, msg_send, AllocAnyThread};
use objc2_foundation::{NSArray, NSData, NSObjectProtocol};

#[link(name = "MetricKit", kind = "framework")]
unsafe extern "C" {}

define_class!(
    // MXMetricManagerSubscriber: only the diagnostics callback is used.
    #[unsafe(super(NSObject))]
    #[name = "MarkieMetricSubscriber"]
    #[ivars = ()]
    struct Subscriber;

    unsafe impl NSObjectProtocol for Subscriber {}

    impl Subscriber {
        #[unsafe(method(didReceiveDiagnosticPayloads:))]
        fn did_receive(&self, payloads: &NSArray<AnyObject>) {
            handle(payloads);
        }

        #[unsafe(method(didReceiveMetricPayloads:))]
        fn did_receive_metrics(&self, _payloads: &NSArray<AnyObject>) {}
    }
);

fn handle(payloads: &NSArray<AnyObject>) {
    for payload in payloads.iter() {
        let data: Option<Retained<NSData>> = unsafe { msg_send![&*payload, JSONRepresentation] };
        if let Some(data) = data {
            crate::reports::record_metrickit_json(&data.to_vec());
        }
    }
}

/// Subscribes to MetricKit and handles the payloads it kept for this app.
pub fn start() {
    let Some(class) = AnyClass::get(c"MXMetricManager") else { return };
    let this: Allocated<Subscriber> = Subscriber::alloc();
    let this = this.set_ivars(());
    let subscriber: Retained<Subscriber> = unsafe { msg_send![super(this), init] };
    unsafe {
        let manager: Retained<AnyObject> = msg_send![class, sharedManager];
        let _: () = msg_send![&*manager, addSubscriber: &*subscriber];
        let past: Option<Retained<NSArray<AnyObject>>> = msg_send![&*manager, pastDiagnosticPayloads];
        if let Some(past) = past {
            handle(&past);
        }
    }
    // The manager holds its subscribers weakly; this one lives for the run.
    std::mem::forget(subscriber);
}
