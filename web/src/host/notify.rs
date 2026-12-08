//! Notifications on the desktop: what the app says when it isn't being looked at. The
//! system's own where the app can post them as itself (macOS, run from its bundle: the
//! one that's clicked brings the app forward), else through whatever the system has for
//! saying one from outside.

use std::process::Command;

/// Posts a notification: `title`, and `body` under it. `id` names what it's about, so one
/// that's still showing is replaced by a later one about the same thing.
pub fn notify(id: &str, title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    if mac::post(id, title, body) {
        return;
    }
    let _ = id;
    let Some(mut command) = outside(title, body) else {
        return;
    };
    // Waited for, so it doesn't linger once it's done; not by the app, which has no use
    // for how it went.
    std::thread::spawn(move || {
        let _ = command.output();
    });
}

/// Keeps the app's clocks running while its window is out of sight, which is when a
/// notification is the only way to hear that a session waits. macOS slows an app nobody
/// is looking at (App Nap), and what watches the sessions would look at them late. This
/// tells it the app has something to do; the machine still sleeps when it's idle.
pub fn keep_listening() {
    #[cfg(target_os = "macos")]
    mac::keep_awake();
}

/// The command that posts one from outside the app, where there is one. What's said goes
/// as arguments, never into a script's text.
fn outside(title: &str, body: &str) -> Option<Command> {
    if cfg!(target_os = "macos") {
        let mut command = Command::new("osascript");
        command
            .args(["-e", "on run argv"])
            .args([
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
            ])
            .args(["-e", "end run", "--", title, body]);
        Some(command)
    } else if cfg!(target_os = "linux") {
        let mut command = Command::new("notify-send");
        command.args(["--app-name=tamale", "--", title, body]);
        Some(command)
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSActivityOptions, NSBundle, NSError, NSProcessInfo, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
        UNNotificationSound, UNUserNotificationCenter,
    };

    /// For as long as the app runs: what's begun here is never ended.
    pub fn keep_awake() {
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("Watching for sessions that wait for you"),
        );
        std::mem::forget(activity);
    }

    /// Posts it as the app, which only an app in a bundle can: `false` for one run
    /// straight from a build, which has no notification center to ask for, and if the
    /// system refuses outright (what it raises stops here, not the app).
    pub fn post(id: &str, title: &str, body: &str) -> bool {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return false;
        }
        let posted = std::panic::AssertUnwindSafe(|| ask_and_post(id, title, body));
        objc2::exception::catch(posted).is_ok()
    }

    fn ask_and_post(id: &str, title: &str, body: &str) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setSound(Some(&UNNotificationSound::defaultSound()));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(id),
            &content,
            None,
        );
        // Asked every time: the first, the system asks the user whether the app may; from
        // then on it only says what they answered.
        let posting = center.clone();
        let allowed = RcBlock::new(move |granted: Bool, _: *mut NSError| {
            if granted.as_bool() {
                posting.addNotificationRequest_withCompletionHandler(&request, None);
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &allowed,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_goes_as_arguments_not_as_script() {
        let Some(command) = outside("T-2 \"quoted\"", "Your verdict; `rm -rf`") else {
            return;
        };
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        // The last two, whole and as they were given.
        assert_eq!(
            args[args.len() - 2..],
            [
                "T-2 \"quoted\"".to_string(),
                "Your verdict; `rm -rf`".to_string()
            ]
        );
        assert!(!args[..args.len() - 2].iter().any(|a| a.contains("quoted")));
    }
}
