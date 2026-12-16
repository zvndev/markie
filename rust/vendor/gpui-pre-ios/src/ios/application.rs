use super::{CallbackSlot, platform::IosPlatformState, window::IosWindowState};
use crate::scene_support::{self, SceneEvent, SceneState};
use gpui::{AppLifecyclePhase, WindowVisibility};
use gpui_apple::main_thread_marker;
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, extern_class, extern_methods,
    msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
    sel,
};
use objc2_foundation::{
    NSDictionary, NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes, NSSet, NSString,
    NSUserActivity, NSUserActivityTypeBrowsingWeb,
};
use objc2_quartz_core::CADisplayLink;
use super::menus::command_tag;
use objc2::runtime::ProtocolObject;
use objc2_ui_kit::{
    UICommand, UIMenuBuilder, UIMenuElementAttributes, UIResponder, UISceneActivationState,
};
use objc2_ui_kit::{
    UIApplication, UIApplicationDelegate, UIApplicationLaunchOptionsKey, UIOpenURLContext, UIScene,
    UISceneConfiguration, UISceneConnectionOptions, UISceneDelegate, UISceneSession, UIWindowScene,
    UIWindowSceneDelegate,
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

#[derive(Default)]
pub(super) struct IosApplicationState {
    running: Cell<bool>,
    finish_launching: CallbackSlot<Box<dyn FnOnce()>>,
    // Markie patch (lane L): GPUI's launch callback has run, in a scene on screen.
    launched: Cell<bool>,
    // Markie patch (lane L): the scene `fill_scene` is opening a window for,
    // so the window reopen opens lands in it (scene_support::window_scene).
    filling: RefCell<Option<Retained<UIScene>>>,
    pub(super) quit: CallbackSlot<Box<dyn FnMut()>>,
    pub(super) open_urls: CallbackSlot<Box<dyn FnMut(Vec<String>)>>,
    pub(super) app_lifecycle: CallbackSlot<Box<dyn FnMut(AppLifecyclePhase)>>,
    pub(super) memory_warning: CallbackSlot<Box<dyn FnMut()>>,
    // Markie patch: one entry per scene session, each hosting one window.
    scenes: RefCell<Vec<SceneEntry>>,
    // Windows opened while no scene was free, each waiting for the scene
    // `request_scene` asked iPadOS for.
    waiting_windows: RefCell<Vec<Weak<IosWindowState>>>,
    pub(super) reopen: CallbackSlot<Box<dyn FnMut()>>,
    // The link retains its delegate target, which only weakly references this state.
    display_link: RefCell<Option<Retained<CADisplayLink>>>,
    windows: RefCell<Vec<Weak<IosWindowState>>>,
}

/// Markie patch: a scene session and the window it shows. The scene is
/// `None` while iPadOS has disconnected it; the session, and the window,
/// stay until the user closes the window.
struct SceneEntry {
    session: Retained<UISceneSession>,
    scene: Option<Retained<UIWindowScene>>,
    window: Weak<IosWindowState>,
    /// Markie patch (lane L): the scene is on screen, from its own
    /// lifecycle callbacks (scene_support.rs).
    foreground: bool,
}

impl SceneEntry {
    fn state(&self) -> SceneState {
        SceneState {
            connected: self.scene.is_some(),
            foreground: self.foreground,
            has_window: self.window.upgrade().is_some(),
        }
    }

    fn id(&self) -> String {
        self.session.persistentIdentifier().to_string()
    }

    fn is_session(&self, session: &UISceneSession) -> bool {
        self.session.persistentIdentifier() == session.persistentIdentifier()
    }

    fn is_scene(&self, scene: &UIScene) -> bool {
        self.scene
            .as_ref()
            .is_some_and(|current| std::ptr::eq::<UIScene>(&***current, scene))
    }
}

thread_local! {
    // UIKit constructs delegates by class name, including on scene restoration.
    // Only delegate initialization and the legacy status-bar setter consult this.
    static CURRENT_PLATFORM: RefCell<Weak<IosPlatformState>> = RefCell::default();
}

pub(super) fn current_platform() -> Option<Rc<IosPlatformState>> {
    CURRENT_PLATFORM.with_borrow(Weak::upgrade)
}

pub(super) fn run(platform: &Rc<IosPlatformState>, on_finish_launching: Box<dyn FnOnce()>) {
    let main_thread = main_thread_marker().expect("UIKit requires the main thread");
    CURRENT_PLATFORM.with_borrow_mut(|current| {
        assert!(
            current.upgrade().is_none(),
            "the iOS application is already running"
        );
        *current = Rc::downgrade(platform);
    });
    assert!(
        !platform.application.running.replace(true),
        "the iOS application is already running"
    );
    platform
        .application
        .finish_launching
        .set(on_finish_launching);
    // UIKit can restore a scene delegate by class name without asking for a new configuration.
    SceneDelegate::class();
    let delegate_class = NSString::from_class(AppDelegate::class());
    UIApplication::main(None, Some(&delegate_class), main_thread);
}

impl IosApplicationState {
    fn set_display_link_paused(&self, paused: bool) {
        let display_link = self.display_link.borrow().clone();
        if let Some(display_link) = display_link {
            display_link.setPaused(paused);
        }
    }

    /// Markie patch (lane L): the display link runs while any scene is on
    /// screen, decided from every scene's own state.
    fn update_display_link(&self) {
        let paused = scene_support::display_link_paused(self.scenes.borrow().iter().map(SceneEntry::state));
        super::trace::trace!("display link {}", if paused { "paused" } else { "running" });
        self.set_display_link_paused(paused);
    }

    /// Markie patch (lane L): a scene callback updates that scene's state,
    /// then the display link.
    fn scene_event(&self, scene: &UIScene, event: SceneEvent) {
        for entry in self.scenes.borrow_mut().iter_mut() {
            if entry.is_scene(scene) {
                entry.foreground = entry.state().after(event).foreground;
            }
        }
        self.update_display_link();
    }

    fn stop_display_link(&self) {
        let display_link = self.display_link.borrow_mut().take();
        if let Some(display_link) = display_link {
            display_link.invalidate();
        }
    }

    /// Markie patch: a connected scene no window has claimed yet, for a new
    /// window to open in. The scene `fill_scene` is filling comes first, then
    /// one on screen (lane L), so a launch window never lands in a scene
    /// iPadOS keeps out of sight (scene_support::window_scene).
    pub(super) fn window_scene(&self) -> Option<Retained<UIWindowScene>> {
        let scenes = self.scenes.borrow();
        let states: Vec<SceneState> = scenes.iter().map(SceneEntry::state).collect();
        let filling = self
            .filling
            .borrow()
            .as_ref()
            .and_then(|filling| scenes.iter().position(|entry| entry.is_scene(filling)));
        scene_support::window_scene(&states, filling).and_then(|index| scenes[index].scene.clone())
    }

    /// Markie patch: the window's scene, for the root view controller.
    pub(super) fn key_window_scene(&self) -> Option<Retained<UIWindowScene>> {
        let mut scene = None;
        self.with_key_window(|window| scene = window.window_scene());
        scene.or_else(|| {
            self.scenes
                .borrow()
                .iter()
                .find_map(|entry| entry.scene.clone())
        })
    }

    pub(super) fn register_window(&self, window: &Rc<IosWindowState>) {
        self.windows.borrow_mut().push(Rc::downgrade(window));
        // Markie patch: claim the scene the window opened in, or wait for one.
        if let Some(scene) = window.window_scene() {
            if let Some(entry) = self
                .scenes
                .borrow_mut()
                .iter_mut()
                .find(|entry| entry.is_scene(&scene))
            {
                entry.window = Rc::downgrade(window);
            }
            return;
        }
        self.waiting_windows.borrow_mut().push(Rc::downgrade(window));
        // Before the first scene connects, the launch scene takes the window.
        if !self.scenes.borrow().is_empty() {
            request_scene();
        }
    }

    pub(super) fn unregister_window(&self, window: &Rc<IosWindowState>) {
        let window = Rc::downgrade(window);
        self.windows
            .borrow_mut()
            .retain(|entry| !entry.ptr_eq(&window));
        self.waiting_windows
            .borrow_mut()
            .retain(|entry| !entry.ptr_eq(&window));
        // Markie patch: a window GPUI closed takes its scene with it, unless
        // it is the last one, which iPadOS keeps for the next launch.
        let session = {
            let mut scenes = self.scenes.borrow_mut();
            let Some(index) = scenes.iter().position(|entry| entry.window.ptr_eq(&window)) else {
                return;
            };
            if scenes.len() == 1 {
                scenes[index].window = Weak::new();
                return;
            }
            scenes.remove(index).session
        };
        if let Some(main_thread) = MainThreadMarker::new() {
            UIApplication::sharedApplication(main_thread)
                .requestSceneSessionDestruction_options_errorHandler(&session, None, None);
        }
    }

    /// Markie patch: a scene connected, new or coming back. It shows the
    /// window it showed before, or the oldest window waiting for a scene.
    /// Returns false when no window wants it.
    fn connect_scene(&self, scene: &UIWindowScene, session: &UISceneSession, foreground: bool) -> bool {
        let existing = self
            .scenes
            .borrow()
            .iter()
            .position(|entry| entry.is_session(session));
        let connected = SceneState::default().after(SceneEvent::Connect { foreground });
        let window = match existing {
            Some(index) => {
                let mut scenes = self.scenes.borrow_mut();
                scenes[index].scene = Some(scene.retain());
                scenes[index].session = session.retain();
                scenes[index].foreground = connected.foreground;
                scenes[index].window.upgrade()
            }
            None => {
                self.scenes.borrow_mut().push(SceneEntry {
                    session: session.retain(),
                    scene: Some(scene.retain()),
                    window: Weak::new(),
                    foreground: connected.foreground,
                });
                None
            }
        };
        let window = window.or_else(|| {
            let mut waiting = self.waiting_windows.borrow_mut();
            while !waiting.is_empty() {
                if let Some(window) = waiting.remove(0).upgrade() {
                    return Some(window);
                }
            }
            None
        });
        let Some(window) = window else {
            return false;
        };
        if let Some(entry) = self
            .scenes
            .borrow_mut()
            .iter_mut()
            .find(|entry| entry.is_session(session))
        {
            entry.window = Rc::downgrade(&window);
        }
        window.attach_to_scene(scene);
        true
    }

    /// Markie patch: the window a scene shows.
    fn window_for_scene(&self, scene: &UIScene) -> Option<Rc<IosWindowState>> {
        self.scenes
            .borrow()
            .iter()
            .find(|entry| entry.is_scene(scene))
            .and_then(|entry| entry.window.upgrade())
    }

    fn owns_scene(&self, scene: &UIScene) -> bool {
        self.scenes.borrow().iter().any(|entry| entry.is_scene(scene))
    }

    /// Markie patch: whether any scene other than this one is on screen,
    /// from each scene's own callbacks (lane L).
    fn other_scene_in_foreground(&self, scene: &UIScene) -> bool {
        !scene_support::last_on_screen(
            self.scenes
                .borrow()
                .iter()
                .filter(|entry| !entry.is_scene(scene))
                .map(SceneEntry::state),
        )
    }

    /// Markie patch (lane L): fills a scene that came on screen with no
    /// window. The app opens one for it, as reopening a windowless app does
    /// on the Mac. A scene still unclaimed after that is destroyed rather
    /// than left black, unless it is the only one.
    fn fill_scene(&self, scene: &UIScene) {
        let unclaimed = |this: &Self| {
            let scenes = this.scenes.borrow();
            scenes.iter().find(|entry| entry.is_scene(scene)).map(SceneEntry::state)
        };
        if unclaimed(self).is_some_and(|state| state.has_window) {
            return;
        }
        super::trace::trace!("scene {} has no window: reopen", scene.session().persistentIdentifier());
        let previous = self.filling.replace(Some(scene.retain()));
        self.reopen.with(|callback| callback());
        *self.filling.borrow_mut() = previous;
        let session = {
            let mut scenes = self.scenes.borrow_mut();
            let Some(index) = scenes.iter().position(|entry| entry.is_scene(scene)) else {
                return;
            };
            let others = scenes.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, entry)| entry.state());
            if !scene_support::destroy_unclaimed(scenes[index].state(), others) {
                return;
            }
            scenes.remove(index).session
        };
        super::trace::trace!("scene {} still has no window: destroyed", session.persistentIdentifier());
        if let Some(main_thread) = MainThreadMarker::new() {
            UIApplication::sharedApplication(main_thread)
                .requestSceneSessionDestruction_options_errorHandler(&session, None, None);
        }
        self.update_display_link();
    }

    /// Markie patch (lane L): a scene came on screen. The app finishes
    /// launching now, so its first window opens in a scene the user sees,
    /// never in one iPadOS connected out of sight. A scene that comes on
    /// screen later with no window gets one, or is destroyed.
    ///
    /// A scene that connects out of sight after the launch is filled at once
    /// (`scene_connected`). One that connects out of sight before it waits:
    /// the app has no windows to open until it launches. It is filled right
    /// after the launch, so no connected scene stays free for the next
    /// window the user opens to land in out of sight.
    fn scene_on_screen(&self, scene: &UIScene) {
        if let Some(launch) = self.finish_launching.take() {
            super::trace::trace!("launch in scene {}", scene.session().persistentIdentifier());
            self.launched.set(true);
            // GPUI's first window opens in this scene (window_scene).
            launch();
            let unfilled: Vec<Retained<UIWindowScene>> = {
                let scenes = self.scenes.borrow();
                let states: Vec<SceneState> = scenes.iter().map(SceneEntry::state).collect();
                let launch_scene = scenes.iter().position(|entry| entry.is_scene(scene));
                scene_support::unfilled_after_launch(&states, launch_scene)
                    .into_iter()
                    .filter_map(|index| scenes[index].scene.clone())
                    .collect()
            };
            for other in unfilled {
                self.fill_scene(&other);
            }
            return;
        }
        self.fill_scene(scene);
    }

    /// Markie patch (lane L): a scene connected. On screen, it may take the
    /// launch. Out of sight after the launch, it gets a window now, as every
    /// connected scene did before, or is destroyed.
    fn scene_connected(&self, scene: &UIScene, foreground: bool) {
        if foreground {
            self.scene_on_screen(scene);
        } else if self.launched.get() {
            self.fill_scene(scene);
        }
    }

    /// Markie patch (lane L): with `GPUI_IOS_TEST_LATE_DISCARD` set, the
    /// first scene to become active hears, once, that its own session was
    /// discarded, as iPadOS can report after a kill. The UI tests use it to
    /// show the launch window survives. Unset, it does nothing.
    fn test_late_discard(&self, scene: &UIScene) {
        thread_local!(static SENT: Cell<bool> = const { Cell::new(false) });
        if std::env::var_os("GPUI_IOS_TEST_LATE_DISCARD").is_none() || SENT.replace(true) {
            return;
        }
        super::trace::trace!("test: late discard of {}", scene.session().persistentIdentifier());
        self.discard_sessions(&NSSet::from_retained_slice(&[scene.session()]));
    }

    /// Markie patch (lane L): with `GPUI_IOS_TEST_FORGET_SESSIONS` set, once
    /// a scene is active, every session iPadOS keeps with no scene connected
    /// is destroyed, once. A UI test that leaves sessions over sets it, so the
    /// tests after it start with none. Unset, it does nothing: a user's
    /// leftover sessions are windows iPadOS can bring back.
    fn test_forget_sessions(&self) {
        thread_local!(static DONE: Cell<bool> = const { Cell::new(false) });
        if std::env::var_os("GPUI_IOS_TEST_FORGET_SESSIONS").is_none() || DONE.replace(true) {
            return;
        }
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let application = UIApplication::sharedApplication(main_thread);
        for session in application.openSessions().iter() {
            if session.scene().is_none() {
                super::trace::trace!("test: forget session {}", session.persistentIdentifier());
                application.requestSceneSessionDestruction_options_errorHandler(&session, None, None);
            }
        }
    }

    /// Markie patch: the user closed a window's scene for good. A session
    /// with a scene connected now is never closed here (lane L): iPadOS can
    /// report a killed launch's session discarded after it connected the new
    /// launch's under the same identifier (scene_support.rs).
    fn discard_sessions(&self, sessions: &NSSet<UISceneSession>) {
        let mut closed = Vec::new();
        self.scenes.borrow_mut().retain(|entry| {
            let named = sessions.iter().any(|session| entry.is_session(&session));
            if named && !scene_support::discard_closes(entry.state()) {
                super::trace::trace!("kept connected session {} iPadOS reported discarded", entry.id());
                return true;
            }
            if named {
                closed.push(entry.window.clone());
            }
            !named
        });
        for window in closed {
            if let Some(window) = window.upgrade() {
                window.scene_closed();
            }
        }
    }

    /// Markie patch: the window in the key scene, the one in front.
    pub(super) fn with_key_window(&self, mut callback: impl FnMut(&Rc<IosWindowState>)) {
        let windows = self.windows.borrow().clone();
        let key = windows
            .iter()
            .filter_map(Weak::upgrade)
            .find(|window| window.is_key_window())
            .or_else(|| windows.iter().rev().find_map(Weak::upgrade));
        if let Some(window) = key {
            callback(&window);
        }
    }

    pub(super) fn with_windows(&self, mut callback: impl FnMut(&IosWindowState)) {
        // Native callbacks may open or close windows. Do not hold a registry borrow
        // across them, and skip snapshot entries that have since been unregistered.
        let windows = self.windows.borrow().clone();
        for window in windows {
            if self
                .windows
                .borrow()
                .iter()
                .any(|entry| entry.ptr_eq(&window))
            {
                // The snapshot's Weak keeps its allocation identity from being reused.
                // The strong guard survives synchronous closure of this window.
                if let Some(window) = window.upgrade() {
                    callback(&window);
                }
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn finish_launching(&self) {
        let callback = self.finish_launching.take();
        if let Some(callback) = callback {
            callback();
        }
    }

    fn notify_memory_warning(&self) {
        self.memory_warning.with(|callback| callback());
    }

    // Markie patch: scenes report their own lifecycle (notify_scene_lifecycle).
    #[cfg_attr(not(test), allow(dead_code))]
    fn notify_app_lifecycle(&self, phase: AppLifecyclePhase) {
        match phase {
            AppLifecyclePhase::Foreground => self.with_windows(|window| {
                window.notify_visibility_change(WindowVisibility::Visible);
            }),
            AppLifecyclePhase::Active => {
                self.with_windows(|window| window.notify_active_status_change(true));
            }
            AppLifecyclePhase::Inactive => {
                self.with_windows(|window| window.notify_active_status_change(false));
            }
            AppLifecyclePhase::Background | AppLifecyclePhase::Disconnected => {
                self.with_windows(|window| window.notify_active_status_change(false));
                // An activation observer may have closed a window; revisit the registry.
                self.with_windows(|window| {
                    window.notify_visibility_change(WindowVisibility::Hidden)
                });
            }
        }
        self.app_lifecycle.with(|callback| callback(phase));
    }

    /// Markie patch: a scene's lifecycle reaches its own window, and the app
    /// hears it as before. The app goes to the background, or disconnects,
    /// only when its last scene does.
    fn notify_scene_lifecycle(&self, scene: &UIScene, phase: AppLifecyclePhase) {
        if let Some(window) = self.window_for_scene(scene) {
            match phase {
                AppLifecyclePhase::Foreground => {
                    window.notify_visibility_change(WindowVisibility::Visible)
                }
                AppLifecyclePhase::Active => window.notify_active_status_change(true),
                AppLifecyclePhase::Inactive => window.notify_active_status_change(false),
                AppLifecyclePhase::Background | AppLifecyclePhase::Disconnected => {
                    window.notify_active_status_change(false);
                    window.notify_visibility_change(WindowVisibility::Hidden);
                }
            }
        }
        let app_wide = match phase {
            AppLifecyclePhase::Background => !self.other_scene_in_foreground(scene),
            AppLifecyclePhase::Disconnected => !self
                .scenes
                .borrow()
                .iter()
                .any(|entry| entry.scene.is_some() && !entry.is_scene(scene)),
            _ => true,
        };
        super::trace::trace!("scene lifecycle {phase:?}, app-wide {app_wide}");
        if app_wide {
            self.app_lifecycle.with(|callback| callback(phase));
        }
    }

    fn open_urls(&self, contexts: &NSSet<UIOpenURLContext>) {
        if contexts.is_empty() {
            return;
        }
        let urls = contexts
            .iter()
            .filter_map(|context| context.URL().absoluteString().map(|url| url.to_string()))
            .collect();
        self.open_urls.with(|callback| callback(urls));
    }

    fn continue_user_activity(&self, activity: &NSUserActivity) {
        if &*activity.activityType() != unsafe { NSUserActivityTypeBrowsingWeb } {
            return;
        }
        let Some(url) = activity.webpageURL().and_then(|url| url.absoluteString()) else {
            return;
        };
        self.open_urls
            .with(|callback| callback(vec![url.to_string()]));
    }
}

impl Drop for IosApplicationState {
    fn drop(&mut self) {
        self.stop_display_link();
    }
}

extern_class!(
    #[unsafe(super = NSObject)]
    #[name = "UISceneConnectionOptions"]
    struct SceneConnectionOptions;
);

impl SceneConnectionOptions {
    extern_methods!(
        // iOS 18 can return nil on an ordinary launch despite the SDK's nonnull annotation.
        #[unsafe(method(URLContexts))]
        #[unsafe(method_family = none)]
        fn url_contexts(&self) -> Option<Retained<NSSet<UIOpenURLContext>>>;

        #[unsafe(method(userActivities))]
        #[unsafe(method_family = none)]
        fn user_activities(&self) -> Option<Retained<NSSet<NSUserActivity>>>;
    );
}

define_class!(
    // Markie patch: a UIResponder, at the end of the responder chain, so
    // UIKit asks it to build the main menu and sends it menu commands.
    #[unsafe(super(UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIIosAppDelegate"]
    #[ivars = Weak<IosPlatformState>]
    struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    impl AppDelegate {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Retained<Self> {
            let platform = current_platform()
                .map(|platform| Rc::downgrade(&platform))
                .unwrap_or_default();
            let this = this.set_ivars(platform);
            unsafe { msg_send![super(this), init] }
        }

        // Markie patch: the menu bar (menus.rs).
        #[unsafe(method(buildMenuWithBuilder:))]
        fn build_menu(&self, builder: &ProtocolObject<dyn UIMenuBuilder>) {
            unsafe {
                let _: () = msg_send![super(self), buildMenuWithBuilder: builder];
            }
            if let Some(platform) = self.ivars().upgrade() {
                platform.build_main_menu(builder);
            }
        }

        #[unsafe(method(gpuiMenuItem:))]
        fn menu_item(&self, command: &UICommand) {
            if let (Some(platform), Some(tag)) = (self.ivars().upgrade(), command_tag(command)) {
                platform.perform_menu_item(tag);
            }
        }

        #[unsafe(method(validateCommand:))]
        fn validate_command(&self, command: &UICommand) {
            unsafe {
                let _: () = msg_send![super(self), validateCommand: command];
            }
            if unsafe { command.action() } != sel!(gpuiMenuItem:) {
                return;
            }
            if let (Some(platform), Some(tag)) = (self.ivars().upgrade(), command_tag(command)) {
                let enabled = platform.validate_menu_item(tag);
                command.setAttributes(if enabled {
                    UIMenuElementAttributes::empty()
                } else {
                    UIMenuElementAttributes::Disabled
                });
            }
        }
    }

    unsafe impl UIApplicationDelegate for AppDelegate {
        #[unsafe(method(application:didFinishLaunchingWithOptions:))]
        unsafe fn did_finish_launching(
            &self,
            _application: &UIApplication,
            _options: Option<&NSDictionary<UIApplicationLaunchOptionsKey, AnyObject>>,
        ) -> bool {
            super::trace::trace!("app launch, open sessions {:?}", open_session_ids(_application));
            // GPUI's launch callback runs when a scene is ready to host its window.
            true
        }

        #[unsafe(method_id(application:configurationForConnectingSceneSession:options:))]
        fn configuration_for_scene(
            &self,
            _application: &UIApplication,
            session: &UISceneSession,
            _options: &UISceneConnectionOptions,
        ) -> Retained<UISceneConfiguration> {
            let configuration = UISceneConfiguration::initWithName_sessionRole(
                UISceneConfiguration::alloc(self.mtm()),
                Some(&NSString::from_str("Default Configuration")),
                &session.role(),
            );
            unsafe {
                configuration.setDelegateClass(Some(SceneDelegate::class()));
            }
            configuration
        }

        // Markie patch: closing a window's scene closes the window.
        #[unsafe(method(application:didDiscardSceneSessions:))]
        fn did_discard_scene_sessions(
            &self,
            _application: &UIApplication,
            sessions: &NSSet<UISceneSession>,
        ) {
            super::trace::trace!(
                "discarded sessions {:?}",
                sessions.iter().map(|session| session.persistentIdentifier().to_string()).collect::<Vec<_>>()
            );
            if let Some(platform) = self.ivars().upgrade() {
                platform.application.discard_sessions(sessions);
            }
        }

        #[unsafe(method(applicationDidReceiveMemoryWarning:))]
        fn did_receive_memory_warning(&self, _application: &UIApplication) {
            if let Some(platform) = self.ivars().upgrade() {
                platform.application.notify_memory_warning();
            }
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _application: &UIApplication) {
            if let Some(platform) = self.ivars().upgrade() {
                if let Some(mut callback) = platform.application.quit.take() {
                    callback();
                }
            }
        }
    }
);

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIIosSceneDelegate"]
    #[ivars = Weak<IosPlatformState>]
    struct SceneDelegate;

    unsafe impl NSObjectProtocol for SceneDelegate {}
    unsafe impl UIWindowSceneDelegate for SceneDelegate {}

    impl SceneDelegate {
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Retained<Self> {
            let platform = current_platform()
                .map(|platform| Rc::downgrade(&platform))
                .unwrap_or_default();
            let this = this.set_ivars(platform);
            unsafe { msg_send![super(this), init] }
        }

        #[unsafe(method(renderFrame:))]
        fn render_frame(&self, _display_link: &CADisplayLink) {
            if let Some(platform) = self.ivars().upgrade() {
                platform.application.with_windows(IosWindowState::request_frame);
            }
        }
    }

    unsafe impl UISceneDelegate for SceneDelegate {
        #[unsafe(method(scene:willConnectToSession:options:))]
        fn will_connect(
            &self,
            scene: &UIScene,
            session: &UISceneSession,
            options: &SceneConnectionOptions,
        ) {
            let Some(scene) = scene.downcast_ref::<UIWindowScene>() else {
                return;
            };
            let Some(platform) = self.ivars().upgrade() else {
                return;
            };
            let application = &platform.application;
            // Markie patch: every scene shows a window of its own.
            let foreground = matches!(
                scene.activationState(),
                UISceneActivationState::ForegroundActive | UISceneActivationState::ForegroundInactive
            );
            let shown = application.connect_scene(scene, session, foreground);
            super::trace::trace!(
                "scene connect {} shown {} state {:?}, open sessions {:?}",
                session.persistentIdentifier(),
                shown,
                scene.activationState(),
                open_session_ids(&UIApplication::sharedApplication(self.mtm()))
            );
            application.scene_connected(scene, foreground);
            if let Some(contexts) = options.url_contexts() {
                application.open_urls(&contexts);
            }
            if let Some(activities) = options.user_activities() {
                for activity in activities.iter() {
                    application.continue_user_activity(&activity);
                }
            }

            // Markie patch: one display link draws every window.
            if application.display_link.borrow().is_none() {
                let display_link = unsafe {
                    let display_link =
                        CADisplayLink::displayLinkWithTarget_selector(self, sel!(renderFrame:));
                    display_link.setPaused(true);
                    display_link.addToRunLoop_forMode(
                        &NSRunLoop::mainRunLoop(),
                        NSRunLoopCommonModes,
                    );
                    display_link
                };
                *application.display_link.borrow_mut() = Some(display_link);
            }
            application.update_display_link();
        }

        #[unsafe(method(sceneDidDisconnect:))]
        fn did_disconnect(&self, scene: &UIScene) {
            super::trace::trace!("scene disconnect {}", scene.session().persistentIdentifier());
            if let Some(platform) = self.platform_for_scene(scene) {
                let application = &platform.application;
                application.notify_scene_lifecycle(scene, AppLifecyclePhase::Disconnected);
                application.scene_event(scene, SceneEvent::DidDisconnect);
                let mut last = true;
                for entry in application.scenes.borrow_mut().iter_mut() {
                    if entry.is_scene(scene) {
                        entry.scene = None;
                    } else if entry.scene.is_some() {
                        last = false;
                    }
                }
                if last {
                    application.stop_display_link();
                }
            }
        }

        #[unsafe(method(sceneWillEnterForeground:))]
        fn will_enter_foreground(&self, scene: &UIScene) {
            super::trace::trace!("scene foreground {}", scene.session().persistentIdentifier());
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.scene_event(scene, SceneEvent::WillEnterForeground);
                platform.application.scene_on_screen(scene);
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Foreground);
            }
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn did_become_active(&self, scene: &UIScene) {
            super::trace::trace!("scene active {}", scene.session().persistentIdentifier());
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.scene_event(scene, SceneEvent::DidBecomeActive);
                platform.application.scene_on_screen(scene);
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Active);
                platform.application.test_late_discard(scene);
                platform.application.test_forget_sessions();
            }
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn will_resign_active(&self, scene: &UIScene) {
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.scene_event(scene, SceneEvent::WillResignActive);
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Inactive);
            }
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn did_enter_background(&self, scene: &UIScene) {
            super::trace::trace!("scene background {}", scene.session().persistentIdentifier());
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.scene_event(scene, SceneEvent::DidEnterBackground);
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Background);
            }
        }

        #[unsafe(method(scene:openURLContexts:))]
        fn open_url_contexts(&self, scene: &UIScene, contexts: &NSSet<UIOpenURLContext>) {
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.open_urls(contexts);
            }
        }

        #[unsafe(method(scene:continueUserActivity:))]
        fn continue_user_activity(&self, scene: &UIScene, activity: &NSUserActivity) {
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.continue_user_activity(activity);
            }
        }
    }
);

fn open_session_ids(application: &UIApplication) -> Vec<String> {
    application
        .openSessions()
        .iter()
        .map(|session| {
            format!(
                "{} {}",
                session.persistentIdentifier(),
                if session.scene().is_some() { "connected" } else { "not connected" }
            )
        })
        .collect()
}

/// Markie patch: asks iPadOS for a new scene, for a window opened while no
/// scene was free. The scene connects later and shows the window.
#[allow(deprecated)] // `activateSceneSessionForRequest:` needs iOS 17.
fn request_scene() {
    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let handler = block2::RcBlock::new(|error: std::ptr::NonNull<objc2_foundation::NSError>| {
        log::error!("iPadOS refused a new window: {:?}", unsafe { error.as_ref() });
    });
    UIApplication::sharedApplication(main_thread)
        .requestSceneSessionActivation_userActivity_options_errorHandler(
            None,
            None,
            None,
            Some(&handler),
        );
}

impl SceneDelegate {
    fn platform_for_scene(&self, scene: &UIScene) -> Option<Rc<IosPlatformState>> {
        let platform = self.ivars().upgrade()?;
        let owns_scene = platform.application.owns_scene(scene);
        owns_scene.then_some(platform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn browsing_activity_delivers_url_without_losing_query_or_fragment() {
        use objc2::AnyThread;
        use objc2_foundation::NSURL;

        let state = IosApplicationState::default();
        let received = Rc::new(RefCell::new(Vec::new()));
        state.open_urls.set(Box::new({
            let received = received.clone();
            move |urls| received.borrow_mut().extend(urls)
        }));
        let url_string = "https://example.com/thread/123?source=link#selection";
        let url = NSURL::URLWithString(&NSString::from_str(url_string)).expect("test URL is valid");
        let activity = NSUserActivity::initWithActivityType(NSUserActivity::alloc(), unsafe {
            NSUserActivityTypeBrowsingWeb
        });
        state.continue_user_activity(&activity);
        assert!(received.borrow().is_empty());

        activity.setWebpageURL(Some(&url));
        state.continue_user_activity(&activity);
        assert_eq!(*received.borrow(), vec![url_string.to_string()]);

        let unrelated = NSUserActivity::initWithActivityType(
            NSUserActivity::alloc(),
            &NSString::from_str("com.example.edit"),
        );
        unrelated.setWebpageURL(Some(&url));
        state.continue_user_activity(&unrelated);
        assert_eq!(*received.borrow(), vec![url_string.to_string()]);
    }

    #[test]
    fn launch_callback_runs_once_and_can_register_callbacks() {
        let state = Rc::new(IosApplicationState::default());
        let launches = Rc::new(Cell::new(0));
        state.finish_launching.set(Box::new({
            let state = Rc::downgrade(&state);
            let launches = launches.clone();
            move || {
                launches.set(launches.get() + 1);
                state.upgrade().unwrap().memory_warning.set(Box::new(|| {}));
            }
        }));
        state.finish_launching();
        state.finish_launching();
        assert_eq!(launches.get(), 1);
        assert!(state.memory_warning.take().is_some());
    }

    #[test]
    fn lifecycle_callback_replacement_survives_dispatch() {
        let state = Rc::new(IosApplicationState::default());
        let events = Rc::new(RefCell::new(Vec::new()));
        state.app_lifecycle.set(Box::new({
            let state = Rc::downgrade(&state);
            let events = events.clone();
            move |phase| {
                events.borrow_mut().push((0, phase));
                state.upgrade().unwrap().app_lifecycle.set(Box::new({
                    let events = events.clone();
                    move |phase| events.borrow_mut().push((1, phase))
                }));
            }
        }));
        state.notify_app_lifecycle(AppLifecyclePhase::Foreground);
        state.notify_app_lifecycle(AppLifecyclePhase::Active);
        assert_eq!(
            *events.borrow(),
            [
                (0, AppLifecyclePhase::Foreground),
                (1, AppLifecyclePhase::Active)
            ]
        );
    }

    #[test]
    fn memory_warning_callback_is_restored_after_dispatch() {
        let state = Rc::new(IosApplicationState::default());
        let warnings = Rc::new(Cell::new(0));
        state.memory_warning.set(Box::new({
            let state = Rc::downgrade(&state);
            let warnings = warnings.clone();
            move || {
                warnings.set(warnings.get() + 1);
                state.upgrade().unwrap().quit.set(Box::new(|| {}));
            }
        }));
        state.notify_memory_warning();
        state.notify_memory_warning();
        assert_eq!(warnings.get(), 2);
        assert!(state.quit.take().is_some());
    }

    #[test]
    fn lifecycle_removal_survives_reentrant_dispatch() {
        let state = Rc::new(IosApplicationState::default());
        let events = Rc::new(RefCell::new(Vec::new()));
        state.app_lifecycle.set(Box::new({
            let state = Rc::downgrade(&state);
            let events = events.clone();
            move |phase| {
                events.borrow_mut().push(phase);
                let state = state.upgrade().unwrap();
                state.app_lifecycle.take();
                state.notify_app_lifecycle(AppLifecyclePhase::Inactive);
            }
        }));
        state.notify_app_lifecycle(AppLifecyclePhase::Disconnected);
        state.notify_app_lifecycle(AppLifecyclePhase::Foreground);
        assert_eq!(*events.borrow(), [AppLifecyclePhase::Disconnected]);
    }

    #[test]
    fn application_callbacks_are_not_shared_between_platforms() {
        let first = IosApplicationState::default();
        let second = IosApplicationState::default();
        let warnings = Rc::new(Cell::new(0));
        first.memory_warning.set(Box::new({
            let warnings = warnings.clone();
            move || warnings.set(warnings.get() + 1)
        }));
        second.notify_memory_warning();
        assert_eq!(warnings.get(), 0);
        first.notify_memory_warning();
        assert_eq!(warnings.get(), 1);
    }
}
