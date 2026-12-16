//! Markie patch (iPad lane L, ENG-9511): the rules gpui_ios follows for its
//! scene sessions, platform-free so their tests run on the host.
//!
//! iPadOS sends each scene its own callbacks, and across scenes in no fixed
//! order. Two orders left, or could leave, a launch black for good:
//!
//! - After a test or the system kills the app, the next launch hears that the
//!   killed session was discarded, and connects a new one under the same
//!   identifier. The discard can arrive after the connect. Matched by
//!   identifier, it closed the window that had just opened, and nothing drew
//!   again. This is the black launch the UI suite hit.
//! - The display link paused when one scene went to the background while
//!   the other scenes' activation states did not read as foreground yet,
//!   even if one was on its way there. Nothing would draw until the next
//!   foreground callback.
//!
//! So each scene's state is kept from its own callbacks, and every decision
//! is made from those states, never from one callback's view of the others.

/// What gpui_ios knows of one scene session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SceneState {
    /// A scene is connected for the session.
    pub connected: bool,
    /// The scene entered the foreground and has not left it.
    pub foreground: bool,
    /// A GPUI window shows in it.
    pub has_window: bool,
}

/// A scene callback, as it changes the scene's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SceneEvent {
    /// `scene:willConnectToSession:options:`, with whether the scene is in
    /// the foreground already.
    Connect { foreground: bool },
    WillEnterForeground,
    DidBecomeActive,
    WillResignActive,
    DidEnterBackground,
    DidDisconnect,
}

impl SceneState {
    /// The state after `event`.
    pub(crate) fn after(self, event: SceneEvent) -> Self {
        match event {
            SceneEvent::Connect { foreground } => Self { connected: true, foreground, ..self },
            // Active, or about to be: on screen either way.
            SceneEvent::WillEnterForeground | SceneEvent::DidBecomeActive | SceneEvent::WillResignActive => {
                Self { foreground: true, ..self }
            }
            SceneEvent::DidEnterBackground => Self { foreground: false, ..self },
            SceneEvent::DidDisconnect => Self { connected: false, foreground: false, ..self },
        }
    }

    fn on_screen(self) -> bool {
        self.connected && self.foreground
    }
}

/// The one display link draws every window, so it runs while any scene is
/// on screen.
pub(crate) fn display_link_paused(scenes: impl IntoIterator<Item = SceneState>) -> bool {
    !scenes.into_iter().any(SceneState::on_screen)
}

/// Whether the app as a whole goes to the background when `scene` does: only
/// when no other scene is on screen.
pub(crate) fn last_on_screen(others: impl IntoIterator<Item = SceneState>) -> bool {
    !others.into_iter().any(SceneState::on_screen)
}

/// iPadOS reported a session discarded. Its window closes only if no scene is
/// connected for it now: a connected session under that identifier is the
/// launch's new one, not the one iPadOS discarded.
pub(crate) fn discard_closes(scene: SceneState) -> bool {
    !scene.connected
}

/// A scene the app had its chance to fill, at launch or when it came on
/// screen, and that no window claimed. It is destroyed rather than left
/// black, unless it is the app's only scene, which a window opened later
/// still takes.
pub(crate) fn destroy_unclaimed(scene: SceneState, others: impl IntoIterator<Item = SceneState>) -> bool {
    scene.connected && !scene.has_window && others.into_iter().any(|other| other.connected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use SceneEvent::*;

    fn replay(events: &[SceneEvent]) -> SceneState {
        events.iter().fold(SceneState::default(), |state, &event| state.after(event))
    }

    #[test]
    fn a_launch_scene_is_on_screen_once_it_enters_the_foreground() {
        let launch = replay(&[Connect { foreground: false }, WillEnterForeground, DidBecomeActive]);
        assert!(launch.foreground);
        assert!(!display_link_paused([launch]));
    }

    #[test]
    fn a_scene_that_connects_on_screen_needs_no_foreground_callback() {
        assert!(!display_link_paused([replay(&[Connect { foreground: true }])]));
        assert!(!display_link_paused([replay(&[Connect { foreground: false }, DidBecomeActive])]));
    }

    /// The order that paused the link: the front scene's willEnterForeground
    /// first, then the leftover's didEnterBackground, while the front scene's
    /// activation state still read as unattached.
    #[test]
    fn a_leftover_going_to_the_background_never_pauses_the_front_scene() {
        let front = replay(&[Connect { foreground: false }, WillEnterForeground]);
        let leftover = replay(&[Connect { foreground: false }, WillEnterForeground, DidEnterBackground]);
        assert!(!display_link_paused([leftover, front]));
        assert!(!last_on_screen([front]), "the app stays in the foreground");
    }

    #[test]
    fn the_link_pauses_when_the_last_scene_leaves_the_screen() {
        let one = replay(&[Connect { foreground: false }, WillEnterForeground, DidEnterBackground]);
        let two = replay(&[Connect { foreground: false }, WillEnterForeground, DidDisconnect]);
        assert!(display_link_paused([one, two]));
        assert!(last_on_screen([two]));
    }

    /// iPadOS discards the killed launch's session and connects the new one
    /// under the same identifier; the discard may come after the connect.
    #[test]
    fn a_late_discard_never_closes_the_connected_launch_window() {
        let launch = SceneState { has_window: true, ..replay(&[Connect { foreground: false }, WillEnterForeground]) };
        assert!(!discard_closes(launch));
    }

    #[test]
    fn a_discarded_hidden_window_closes() {
        let hidden = SceneState { has_window: true, ..replay(&[Connect { foreground: false }, DidDisconnect]) };
        assert!(discard_closes(hidden));
    }

    #[test]
    fn an_unclaimed_extra_scene_is_destroyed_but_never_the_only_one() {
        let unclaimed = replay(&[Connect { foreground: true }]);
        let shown = SceneState { has_window: true, ..unclaimed };
        assert!(destroy_unclaimed(unclaimed, [shown]));
        assert!(!destroy_unclaimed(unclaimed, []));
        assert!(!destroy_unclaimed(shown, [unclaimed]));
        let gone = replay(&[Connect { foreground: false }, DidDisconnect]);
        assert!(!destroy_unclaimed(unclaimed, [gone]), "a disconnected session is not a scene that shows");
    }
}
