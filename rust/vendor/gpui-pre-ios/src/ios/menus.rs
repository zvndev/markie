//! Markie patch: the iPad menu bar.
//!
//! `set_menus` turns GPUI's menus into `UIMenu`s, built when UIKit asks the
//! app delegate to `buildMenuWithBuilder:`. Every item with a single-keystroke
//! binding becomes a `UIKeyCommand`, so iPadOS shows its shortcut in the menu
//! bar (iPadOS 26 and later) and in the overlay shown while Command is held.
//!
//! A chosen item, from the menu or its shortcut, first goes to the key window
//! as its keystroke, the way AppKit offers a key equivalent to the window
//! before the menu. Only if GPUI leaves the keystroke does the item's action
//! go to `on_app_menu_action`. UIKit takes a key command's press before the
//! responder sees it, so without this a menu shortcut would bypass bindings
//! that give the same keys another meaning in a focused editor or field.

use super::platform::IosPlatformState;
use crate::keys::{self, MenuKeyInput};
use gpui::{Action, KeyContext, KeyDownEvent, Keymap, Keystroke, Menu, MenuItem, OperatingSystem};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject, sel};
use objc2_foundation::{NSArray, NSCopying, NSNumber, NSString};
use objc2_ui_kit::{
    UICommand, UIKeyCommand, UIKeyInputDelete, UIKeyInputDownArrow, UIKeyInputEnd,
    UIKeyInputEscape, UIKeyInputF2, UIKeyInputF3, UIKeyInputF4, UIKeyInputF5,
    UIKeyInputF6, UIKeyInputF7, UIKeyInputF8, UIKeyInputF9, UIKeyInputF10, UIKeyInputF11,
    UIKeyInputF12, UIKeyInputHome, UIKeyInputLeftArrow, UIKeyInputPageDown, UIKeyInputPageUp,
    UIKeyInputRightArrow, UIKeyInputUpArrow, UIKeyModifierFlags, UIMenu, UIMenuApplication,
    UIMenuBuilder, UIMenuEdit, UIMenuElement, UIMenuElementAttributes, UIMenuElementState,
    UIMenuFile, UIMenuFormat, UIMenuHelp, UIMenuIdentifier, UIMenuOptions, UIMenuSystem,
    UIMenuView, UIMenuWindow,
};
use std::collections::HashSet;

/// The menus as last set, with each item's action and keystroke by tag.
#[derive(Default)]
pub(super) struct IosMenus {
    menus: Vec<MenuSpec>,
    items: Vec<ItemAction>,
}

struct ItemAction {
    action: Box<dyn Action>,
    keystroke: Option<Keystroke>,
    disabled: bool,
}

struct MenuSpec {
    title: String,
    items: Vec<ItemSpec>,
}

enum ItemSpec {
    Separator,
    Action {
        tag: usize,
        title: String,
        checked: bool,
        disabled: bool,
    },
    Submenu(MenuSpec),
}

impl IosMenus {
    /// Records GPUI's menus, resolving each action's shortcut from the keymap
    /// the way the Mac backend does: the first binding that applies in a
    /// default workspace and editor context, else the first binding.
    pub(super) fn new(menus: Vec<Menu>, keymap: &Keymap) -> Self {
        let mut this = Self::default();
        let menus = menus
            .into_iter()
            .map(|menu| this.menu(menu, keymap))
            .collect();
        this.menus = menus;
        this
    }

    fn menu(&mut self, menu: Menu, keymap: &Keymap) -> MenuSpec {
        MenuSpec {
            title: menu.name.to_string(),
            items: menu
                .items
                .into_iter()
                .filter_map(|item| self.item(item, keymap))
                .collect(),
        }
    }

    fn item(&mut self, item: MenuItem, keymap: &Keymap) -> Option<ItemSpec> {
        Some(match item {
            MenuItem::Separator => ItemSpec::Separator,
            MenuItem::Submenu(menu) => ItemSpec::Submenu(self.menu(menu, keymap)),
            // macOS's Services menu and the like have no iPad counterpart.
            MenuItem::SystemMenu(_) => return None,
            MenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } => {
                let tag = self.items.len();
                let keystroke = shortcut(keymap, action.as_ref());
                self.items.push(ItemAction {
                    action,
                    keystroke,
                    disabled,
                });
                ItemSpec::Action {
                    tag,
                    title: name.to_string(),
                    checked,
                    disabled,
                }
            }
        })
    }
}

fn shortcut(keymap: &Keymap, action: &dyn Action) -> Option<Keystroke> {
    thread_local! {
        static DEFAULT_CONTEXT: Vec<KeyContext> = {
            let mut workspace = KeyContext::new_with_defaults(OperatingSystem::Ios);
            workspace.add("Workspace");
            let mut pane = KeyContext::new_with_defaults(OperatingSystem::Ios);
            pane.add("Pane");
            let mut editor = KeyContext::new_with_defaults(OperatingSystem::Ios);
            editor.add("Editor");
            pane.extend(&editor);
            workspace.extend(&pane);
            vec![workspace]
        };
    }
    let bindings: Vec<_> = keymap.bindings_for_action(action).collect();
    let binding = DEFAULT_CONTEXT
        .with(|context| {
            bindings.iter().find(|binding| {
                binding
                    .predicate()
                    .is_none_or(|predicate| predicate.eval(context))
            })
        })
        .or_else(|| bindings.first())?;
    // A menu shortcut is one keystroke; chords stay in the keymap.
    match binding.keystrokes() {
        [keystroke] => Some(keystroke.inner().clone()),
        _ => None,
    }
}

impl IosPlatformState {
    pub(super) fn set_menus(&self, menus: Vec<Menu>, keymap: &Keymap) {
        *self.menus.borrow_mut() = IosMenus::new(menus, keymap);
        if let Some(main_thread) = MainThreadMarker::new() {
            UIMenuSystem::mainSystem(main_thread).setNeedsRebuild();
        }
    }

    /// Fills UIKit's main menu from the menus GPUI set. The first GPUI menu
    /// is the app menu, as on the Mac; its items join the iPad app menu.
    /// Markie's other menus replace UIKit's File, Edit, Format, View and
    /// Help menus. A GPUI "Window" menu joins UIKit's, which keeps iPadOS's
    /// own window commands.
    pub(super) fn build_main_menu(&self, builder: &objc2::runtime::ProtocolObject<dyn UIMenuBuilder>) {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        if builder.system() != UIMenuSystem::mainSystem(main_thread) {
            return;
        }
        let menus = self.menus.borrow();
        if menus.menus.is_empty() {
            return;
        }
        let mut builder_state = BuildState {
            main_thread,
            used_shortcuts: HashSet::new(),
            next_identifier: 0,
        };
        for identifier in unsafe { [UIMenuFile, UIMenuEdit, UIMenuFormat, UIMenuView, UIMenuHelp] } {
            builder.removeMenuForIdentifier(identifier);
        }
        let mut previous: Retained<UIMenuIdentifier> = unsafe { UIMenuApplication }.copy();
        for (index, spec) in menus.menus.iter().enumerate() {
            let children = builder_state.children(&spec.items, &menus.items);
            if index == 0 {
                let inline = builder_state.menu("", children, UIMenuOptions::DisplayInline);
                builder.insertChildMenu_atStartOfMenuForIdentifier(&inline, unsafe { UIMenuApplication });
                continue;
            }
            if spec.title == "Window" && builder.menuForIdentifier(unsafe { UIMenuWindow }).is_some() {
                let inline = builder_state.menu("", children, UIMenuOptions::DisplayInline);
                builder.insertChildMenu_atStartOfMenuForIdentifier(&inline, unsafe { UIMenuWindow });
                continue;
            }
            let menu = builder_state.menu(&spec.title, children, UIMenuOptions::empty());
            builder.insertSiblingMenu_afterMenuForIdentifier(&menu, &previous);
            previous = menu.identifier();
        }
    }

    /// An item was chosen, from the menu bar or by its shortcut.
    pub(super) fn perform_menu_item(&self, tag: usize) {
        let item = {
            let menus = self.menus.borrow();
            menus
                .items
                .get(tag)
                .map(|item| (item.action.boxed_clone(), item.keystroke.clone()))
        };
        let Some((action, keystroke)) = item else {
            return;
        };
        if let Some(keystroke) = keystroke {
            let mut handled = false;
            self.application.with_key_window(|window| {
                handled = window.dispatch_key_down(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                });
            });
            if handled {
                return;
            }
        }
        self.menu_action.with(|callback| callback(action.as_ref()));
    }

    /// Whether an item is enabled now, asked as the menu opens and before a
    /// shortcut runs.
    pub(super) fn validate_menu_item(&self, tag: usize) -> bool {
        let action = {
            let menus = self.menus.borrow();
            match menus.items.get(tag) {
                Some(item) if !item.disabled => item.action.boxed_clone(),
                _ => return false,
            }
        };
        self.validate_menu_command
            .with(|callback| callback(action.as_ref()))
            .unwrap_or(true)
    }
}

/// The tag a menu command carries in its property list.
pub(super) fn command_tag(command: &UICommand) -> Option<usize> {
    let list = command.propertyList()?;
    let number = list.downcast_ref::<NSNumber>()?;
    usize::try_from(number.integerValue()).ok()
}

struct BuildState {
    main_thread: MainThreadMarker,
    used_shortcuts: HashSet<(String, isize)>,
    next_identifier: usize,
}

impl BuildState {
    fn menu(
        &mut self,
        title: &str,
        children: Vec<Retained<UIMenuElement>>,
        options: UIMenuOptions,
    ) -> Retained<UIMenu> {
        self.next_identifier += 1;
        let identifier = NSString::from_str(&format!("dev.gpui.menu.{}", self.next_identifier));
        UIMenu::menuWithTitle_image_identifier_options_children(
            &NSString::from_str(title),
            None,
            Some(&identifier),
            options,
            &NSArray::from_retained_slice(&children),
            self.main_thread,
        )
    }

    /// A menu's items. UIKit menus have no separators: the items between two
    /// separators become an inline group, which UIKit draws with a divider.
    fn children(&mut self, specs: &[ItemSpec], items: &[ItemAction]) -> Vec<Retained<UIMenuElement>> {
        let mut groups: Vec<Vec<Retained<UIMenuElement>>> = vec![Vec::new()];
        for spec in specs {
            match spec {
                ItemSpec::Separator => groups.push(Vec::new()),
                ItemSpec::Submenu(menu) => {
                    let children = self.children(&menu.items, items);
                    let menu = self.menu(&menu.title, children, UIMenuOptions::empty());
                    groups.last_mut().unwrap().push(menu.into_super());
                }
                ItemSpec::Action {
                    tag,
                    title,
                    checked,
                    disabled,
                } => {
                    let keystroke = items.get(*tag).and_then(|item| item.keystroke.as_ref());
                    let command = self.command(*tag, title, keystroke);
                    if *checked {
                        command.setState(UIMenuElementState::On);
                    }
                    if *disabled {
                        command.setAttributes(UIMenuElementAttributes::Disabled);
                    }
                    groups.last_mut().unwrap().push(command.into_super());
                }
            }
        }
        groups.retain(|group| !group.is_empty());
        if groups.len() <= 1 {
            return groups.pop().unwrap_or_default();
        }
        groups
            .into_iter()
            .map(|group| self.menu("", group, UIMenuOptions::DisplayInline).into_super())
            .collect()
    }

    fn command(&mut self, tag: usize, title: &str, keystroke: Option<&Keystroke>) -> Retained<UICommand> {
        let title = NSString::from_str(title);
        let tag = NSNumber::new_isize(tag as isize);
        let property_list: &AnyObject = &tag;
        let shortcut = keystroke
            .and_then(keys::menu_key_equivalent)
            .and_then(|(input, flags)| Some((key_command_input(&input)?, flags)))
            // UIKit allows one command per shortcut.
            .filter(|(input, flags)| self.used_shortcuts.insert((input.to_string(), *flags)));
        match shortcut {
            Some((input, flags)) => unsafe {
                UIKeyCommand::commandWithTitle_image_action_input_modifierFlags_propertyList(
                    &title,
                    None,
                    sel!(gpuiMenuItem:),
                    &input,
                    UIKeyModifierFlags(flags),
                    Some(property_list),
                    self.main_thread,
                )
                .into_super()
            },
            None => unsafe {
                UICommand::commandWithTitle_image_action_propertyList(
                    &title,
                    None,
                    sel!(gpuiMenuItem:),
                    Some(property_list),
                    self.main_thread,
                )
            },
        }
    }
}

fn key_command_input(input: &MenuKeyInput) -> Option<Retained<NSString>> {
    let constant: &NSString = unsafe {
        match input {
            MenuKeyInput::Text(text) => return Some(NSString::from_str(text)),
            MenuKeyInput::Up => UIKeyInputUpArrow,
            MenuKeyInput::Down => UIKeyInputDownArrow,
            MenuKeyInput::Left => UIKeyInputLeftArrow,
            MenuKeyInput::Right => UIKeyInputRightArrow,
            MenuKeyInput::Escape => UIKeyInputEscape,
            MenuKeyInput::Home => UIKeyInputHome,
            MenuKeyInput::End => UIKeyInputEnd,
            MenuKeyInput::PageUp => UIKeyInputPageUp,
            MenuKeyInput::PageDown => UIKeyInputPageDown,
            MenuKeyInput::Delete => UIKeyInputDelete,
            MenuKeyInput::Function(number) => match number {
                2 => UIKeyInputF2,
                3 => UIKeyInputF3,
                4 => UIKeyInputF4,
                5 => UIKeyInputF5,
                6 => UIKeyInputF6,
                7 => UIKeyInputF7,
                8 => UIKeyInputF8,
                9 => UIKeyInputF9,
                10 => UIKeyInputF10,
                11 => UIKeyInputF11,
                12 => UIKeyInputF12,
                _ => return None,
            },
        }
    };
    Some(constant.copy())
}
