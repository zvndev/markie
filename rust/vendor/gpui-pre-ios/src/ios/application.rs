use super::{CallbackSlot, platform::IosPlatformState, window::IosWindowState};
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
}

impl SceneEntry {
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

    fn stop_display_link(&self) {
        let display_link = self.display_link.borrow_mut().take();
        if let Some(display_link) = display_link {
            display_link.invalidate();
        }
    }

    /// Markie patch: a connected scene no window has claimed yet, for a new
    /// window to open in.
    pub(super) fn window_scene(&self) -> Option<Retained<UIWindowScene>> {
        self.scenes
            .borrow()
            .iter()
            .find(|entry| entry.window.upgrade().is_none())
            .and_then(|entry| entry.scene.clone())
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
    fn connect_scene(&self, scene: &UIWindowScene, session: &UISceneSession) -> bool {
        let existing = self
            .scenes
            .borrow()
            .iter()
            .position(|entry| entry.is_session(session));
        let window = match existing {
            Some(index) => {
                let mut scenes = self.scenes.borrow_mut();
                scenes[index].scene = Some(scene.retain());
                scenes[index].window.upgrade()
            }
            None => {
                self.scenes.borrow_mut().push(SceneEntry {
                    session: session.retain(),
                    scene: Some(scene.retain()),
                    window: Weak::new(),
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

    /// Markie patch: whether any scene other than this one is on screen.
    fn other_scene_in_foreground(&self, scene: &UIScene) -> bool {
        self.scenes.borrow().iter().any(|entry| {
            entry.scene.as_ref().is_some_and(|other| {
                !std::ptr::eq::<UIScene>(&***other, scene)
                    && matches!(
                        other.activationState(),
                        UISceneActivationState::ForegroundActive
                            | UISceneActivationState::ForegroundInactive
                    )
            })
        })
    }

    /// Markie patch: the user closed a window's scene for good.
    fn discard_sessions(&self, sessions: &NSSet<UISceneSession>) {
        let mut closed = Vec::new();
        self.scenes.borrow_mut().retain(|entry| {
            let discarded = sessions.iter().any(|session| entry.is_session(&session));
            if discarded {
                closed.push(entry.window.clone());
            }
            !discarded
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
            let launching = application.finish_launching.take();
            let shown = application.connect_scene(scene, session);
            if let Some(launch) = launching {
                // GPUI's first window opens in this scene.
                launch();
            } else if !shown {
                // A scene iPadOS opened on its own: the app opens a window
                // for it, which claims it as the free scene.
                application.reopen.with(|callback| callback());
            }
            if let Some(contexts) = options.url_contexts() {
                application.open_urls(&contexts);
            }
            if let Some(activities) = options.user_activities() {
                for activity in activities.iter() {
                    application.continue_user_activity(&activity);
                }
            }

            // Markie patch: one display link draws every window.
            if application.display_link.borrow().is_some() {
                return;
            }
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

        #[unsafe(method(sceneDidDisconnect:))]
        fn did_disconnect(&self, scene: &UIScene) {
            if let Some(platform) = self.platform_for_scene(scene) {
                let application = &platform.application;
                application.notify_scene_lifecycle(scene, AppLifecyclePhase::Disconnected);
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
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.set_display_link_paused(false);
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Foreground);
            }
        }

        #[unsafe(method(sceneDidBecomeActive:))]
        fn did_become_active(&self, scene: &UIScene) {
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Active);
            }
        }

        #[unsafe(method(sceneWillResignActive:))]
        fn will_resign_active(&self, scene: &UIScene) {
            if let Some(platform) = self.platform_for_scene(scene) {
                platform.application.notify_scene_lifecycle(scene, AppLifecyclePhase::Inactive);
            }
        }

        #[unsafe(method(sceneDidEnterBackground:))]
        fn did_enter_background(&self, scene: &UIScene) {
            if let Some(platform) = self.platform_for_scene(scene) {
                if !platform.application.other_scene_in_foreground(scene) {
                    platform.application.set_display_link_paused(true);
                }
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
