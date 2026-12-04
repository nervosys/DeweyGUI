//! The desktop entry point, and the iOS one: the same application the APK
//! runs, drawn as a phone would draw it. The mouse stands in for a finger and
//! a mouse's back button for the system Back button.

use dewey::backend::mobile_host::MobileOptions;
use dewey::mobile::Insets;

fn main() {
    env_logger::init();
    let on_desktop = cfg!(not(target_os = "ios"));
    dewey_mobile_example::run(MobileOptions {
        // A status bar and a gesture bar, so the layout is seen fitting
        // around them before it meets a real phone.
        insets: on_desktop.then_some(Insets {
            top: 24.0,
            right: 0.0,
            bottom: 16.0,
            left: 0.0,
        }),
        mouse_as_touch: on_desktop,
        ..MobileOptions::default()
    });
}
