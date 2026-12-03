//! Native macOS notifications: port of `notification_darwin.m`.
//!
//! `UNUserNotificationCenter` needs an app bundle; `currentNotificationCenter` raises an
//! Objective-C exception in an unbundled binary such as `cargo run`. Without a bundle
//! identifier, notifications fall back to `osascript -e 'display notification ...'`.

use crate::debug_log::LogLevel;

/// How a notification was handed to the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    UserNotifications,
    AppleScript,
    Unsupported,
}

fn report(detail: String, level: LogLevel) {
    crate::debug_log::report("notify", detail, level);
}

/// Whether `path` is an application bundle directory.
pub fn is_app_bundle_path(path: &str) -> bool {
    path.trim_end_matches('/').ends_with(".app")
}

/// The AppleScript for `display notification`, with both strings escaped.
pub fn applescript(title: &str, body: &str) -> String {
    fn quote(s: &str) -> String {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
    format!(
        "display notification {} with title {}",
        quote(body),
        quote(title)
    )
}

/// Requests permission and installs the delegate that shows banners while the app is in
/// the foreground (`InitNotifications`). Call once at startup on the main thread.
pub fn init() {
    #[cfg(target_os = "macos")]
    if macos::bundled() {
        macos::init();
    }
}

/// Delivers a notification (`SendMacNotification`). Errors are logged, not returned, as
/// in the Go build.
pub fn send(title: &str, body: &str) -> Delivery {
    #[cfg(target_os = "macos")]
    {
        if macos::bundled() {
            macos::send(title, body);
            return Delivery::UserNotifications;
        }
        report(
            "no app bundle; falling back to osascript".into(),
            LogLevel::Warn,
        );
        let script = applescript(title, body);
        let spawned = std::thread::Builder::new()
            .name("review-deck-notify".into())
            .spawn(move || {
                match std::process::Command::new("osascript")
                    .args(["-e", &script])
                    .output()
                {
                    Ok(output) if output.status.success() => {}
                    Ok(output) => report(
                        format!(
                            "osascript failed: {}",
                            String::from_utf8_lossy(&output.stderr).trim()
                        ),
                        LogLevel::Error,
                    ),
                    Err(error) => report(format!("osascript: {error}"), LogLevel::Error),
                }
            });
        if let Err(error) = spawned {
            report(format!("notification thread: {error}"), LogLevel::Error);
        }
        Delivery::AppleScript
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, body);
        Delivery::Unsupported
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::OnceLock;

    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, define_class, msg_send};
    use objc2_foundation::{NSBundle, NSDate, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
        UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationSound,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and the class has no ivars.
        #[unsafe(super(NSObject))]
        #[name = "RDNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                completion: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                completion.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::Sound,));
            }
        }
    );

    impl Delegate {
        fn new() -> Retained<Self> {
            let this = Self::alloc().set_ivars(());
            // SAFETY: NSObject's designated initialiser.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Whether the process runs from an `.app` bundle with an identifier. A bare binary
    /// can still report an identifier (for example from an embedded Info.plist).
    pub(super) fn bundled() -> bool {
        static BUNDLED: OnceLock<bool> = OnceLock::new();
        *BUNDLED.get_or_init(|| {
            let bundle = NSBundle::mainBundle();
            bundle.bundleIdentifier().is_some()
                && super::is_app_bundle_path(&bundle.bundlePath().to_string())
        })
    }

    pub(super) fn init() {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = Delegate::new();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The delegate property is weak; keep the delegate for the life of the process.
        std::mem::forget(delegate);
        let handler = RcBlock::new(|_granted: Bool, error: *mut NSError| {
            // SAFETY: the error is null or a valid NSError for the call's duration.
            if let Some(error) = unsafe { error.as_ref() } {
                super::report(format!("auth error: {error}"), super::LogLevel::Error);
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert
                | UNAuthorizationOptions::Sound
                | UNAuthorizationOptions::Badge,
            &handler,
        );
    }

    pub(super) fn send(title: &str, body: &str) {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        let identifier =
            NSString::from_str(&format!("rd-{}", NSDate::date().timeIntervalSince1970()));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &identifier,
            &content,
            None,
        );
        let handler = RcBlock::new(|error: *mut NSError| {
            // SAFETY: as above.
            if let Some(error) = unsafe { error.as_ref() } {
                super::report(format!("send error: {error}"), super::LogLevel::Error);
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, Some(&handler));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_app_bundles_count_as_bundled() {
        assert!(is_app_bundle_path("/Applications/Review Deck.app"));
        assert!(is_app_bundle_path("/tmp/Review Deck.app/"));
        assert!(!is_app_bundle_path("/Users/me/review-deck/target/debug"));
    }

    #[test]
    fn applescript_escapes_quotes_and_backslashes() {
        assert_eq!(
            applescript("Review \"Deck\"", r"a\b"),
            r#"display notification "a\\b" with title "Review \"Deck\"""#
        );
    }
}
