//! Quit in the menu of a Mac, and Command Q. winit's item ends the program at once. Here it closes
//! the window, which asks first when work would be lost.
use eframe::egui::ViewportCommand;
use objc2::{
    ClassType, MainThreadMarker, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObject},
    sel,
};
use objc2_app_kit::NSApplication;

define_class!(
    // SAFETY: NSObject asks nothing of the classes made from it, and this one keeps nothing.
    #[unsafe(super(NSObject))]
    struct Quit;

    impl Quit {
        #[unsafe(method(closeTheWindow:))]
        fn close_the_window(&self, _item: Option<&AnyObject>) {
            if let Some(window) = crate::WINDOW.get() {
                // Nobody sees a question in the Dock.
                window.send_viewport_cmd(ViewportCommand::Minimized(false));
                window.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
);

/// Gives the Quit item its new meaning, once the window and with it the menu is there.
pub(crate) fn like_closing() {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    let menu = app.mainMenu().and_then(|bar| bar.itemAtIndex(0)?.submenu());
    let Some(menu) = menu else { return };
    for item in menu.itemArray() {
        if item.action() == Some(sel!(terminate:)) {
            // SAFETY: `new` makes an object of this class, which has closeTheWindow:. The item does
            // not keep its target, so it is never given back.
            unsafe {
                let quit: Retained<Quit> = msg_send![Quit::class(), new];
                item.setTarget(Some(&quit));
                item.setAction(Some(sel!(closeTheWindow:)));
                std::mem::forget(quit);
            }
        }
    }
}
