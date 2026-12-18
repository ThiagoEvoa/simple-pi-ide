//! GPUI 0.3 exposes only a *will*-quit cleanup hook. `AppKit`'s earlier
//! applicationShouldTerminate: veto is necessary for Dock Quit / OS requests.
//! Keep the bridge here; all policy/dialog/run ownership stays in quit.rs.
use gpui::App;
use objc2::{
    class, msg_send,
    runtime::{AnyObject, Imp, Sel},
    sel,
};
use std::cell::{Cell, RefCell};

thread_local! {
    static ALLOWED: Cell<bool> = const { Cell::new(false) };
    static REQUEST: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

/// Install once on the main thread, after GPUI creates its application delegate.
/// No delegate replacement or existing method swizzling. Fail closed if a newer
/// GPUI adds its own hook; that version needs an explicit compatibility review.
pub fn install(cx: &App) {
    let async_app = cx.to_async();
    REQUEST.with(|request| {
        *request.borrow_mut() = Some(Box::new(move || {
            // Return NSTerminateCancel now; dispatch on the next foreground turn
            // so this also works when terminate: was sent with App borrowed.
            async_app
                .spawn(async |cx| {
                    cx.update(|cx| cx.dispatch_action(&super::Quit));
                })
                .detach();
        }));
    });
    // SAFETY: GPUI has initialized AppKit on this thread. sharedApplication and
    // delegate are borrowed, not retained/released here. We add exactly the
    // NSApplicationDelegate selector with NSUInteger return, object argument,
    // and Objective-C receiver/selector ABI (Q@:@ on 64-bit macOS). Its function
    // is static and accesses only main-thread-local state. Existing GPUI
    // delegate methods/ivars and its will-terminate cleanup remain untouched.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        assert!(!delegate.is_null(), "GPUI application delegate unavailable");
        let class = (&*delegate).class();
        assert!(
            class
                .instance_method(sel!(applicationShouldTerminate:))
                .is_none(),
            "GPUI termination API changed; review the quit guard integration"
        );
        let implementation = std::mem::transmute::<
            extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        assert!(
            objc2::ffi::class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                sel!(applicationShouldTerminate:),
                implementation,
                c"Q@:@".as_ptr()
            )
            .as_bool(),
            "Unable to install quit guard"
        );
    }
}

extern "C-unwind" fn should_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    if ALLOWED.get() {
        1 // NSTerminateNow
    } else {
        REQUEST.with(|request| {
            if let Some(request) = request.borrow().as_ref() {
                request();
            }
        });
        0 // NSTerminateCancel; a confirmed quit issues a fresh terminate:.
    }
}

pub(in crate::app) fn allow_termination() {
    ALLOWED.set(true);
}
