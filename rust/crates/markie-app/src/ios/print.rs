//! The iPad print sheet: `UIPrintInteractionController` with the PDF that
//! markie-export already makes for the Mac's print panel.
use objc2::MainThreadMarker;
use objc2_foundation::{NSData, NSString};
use objc2_ui_kit::{UIPrintInfo, UIPrintInfoOutputType, UIPrintInteractionController};

/// Shows the print sheet for `bytes`, a PDF. True when the sheet opened; the
/// sheet itself is not modal, so whether the person printed is not known here.
pub fn print_pdf(bytes: &[u8], job_name: &str) -> Result<bool, String> {
    let mtm = MainThreadMarker::new().ok_or("Printing must start on the main thread.")?;
    let controller = gpui_ios::ios::top_view_controller().ok_or("There is no window to print from.")?;
    let view = controller.view().ok_or("There is no window to print from.")?;
    let data = NSData::with_bytes(bytes);
    if !UIPrintInteractionController::canPrintData(&data, mtm) {
        return Err("This document cannot be printed.".into());
    }
    let print = UIPrintInteractionController::sharedPrintController(mtm);
    let info = UIPrintInfo::printInfo(mtm);
    info.setOutputType(UIPrintInfoOutputType::General);
    info.setJobName(&NSString::from_str(job_name));
    print.setPrintInfo(Some(&info));
    print.setShowsNumberOfCopies(true);
    // SAFETY: an NSData is a valid printing item; the completion is null.
    let shown = unsafe {
        print.setPrintingItem(Some(&data));
        print.presentFromRect_inView_animated_completionHandler(gpui_ios::ios::anchor_rect(&controller), &view, true, std::ptr::null_mut())
    };
    Ok(shown)
}
