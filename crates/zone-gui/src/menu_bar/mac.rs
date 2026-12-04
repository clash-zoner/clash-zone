//! The macOS status item and global shortcuts. GPUI owns `NSApplication` and the main run loop
//! but has no status-item API, so the menu is built with AppKit directly; shortcuts go through
//! `global-hotkey`, whose events arrive on that same run loop.
//!
//! Not built or run on Linux; written from scratch for this app; it is not built or run on Linux.

// The workspace denies unsafe code; AppKit has no safe binding for what this module needs:
// - `define_class!`: subclassing `NSObject` (`unsafe(super)`), exporting `pick:` to the
//   Objective-C runtime (`unsafe(method)`) and claiming `NSObjectProtocol` (`unsafe impl`);
// - `msg_send![super(target), init]`: the target's initializer;
// - `NSMenuItem::initWithTitle_action_keyEquivalent`: the action must name a selector its
//   target implements;
// - `NSMenuItem::setTarget`: the target is weak, so it must outlive the menu.
// Each site states its SAFETY reasoning.
#![allow(unsafe_code)]

use std::{cell::RefCell, rc::Rc};

use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui_kit::App;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol},
    sel,
};
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::NSString;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use zone_core::{HotkeySettings, Switch};

use crate::{
    bridge::{Command, Shortcut},
    shell::Shell,
    tray_menu::{Check, Entry, Pick, TrayState},
};

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements, and `PickTarget` does not implement
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "ClashZoneMenuTarget"]
    #[ivars = UnboundedSender<isize>]
    /// Every menu entry's action target. It forwards the entry's tag, which is the entry's place
    /// among the picks of the menu last shown; a closed channel means nobody listens any more.
    struct PickTarget;

    impl PickTarget {
        #[unsafe(method(pick:))]
        fn pick(&self, sender: Option<&NSMenuItem>) {
            if let Some(entry) = sender {
                let _ = self.ivars().send(entry.tag());
            }
        }
    }

    // SAFETY: `NSObjectProtocol` has no requirements beyond those `NSObject` already meets.
    unsafe impl NSObjectProtocol for PickTarget {}
);

/// The status item and what its menu's entries do.
struct Item {
    item: Retained<NSStatusItem>,
    /// `NSMenuItem.target` is weak: without this the entries would have nobody to call.
    target: Retained<PickTarget>,
    picks: Vec<Pick>,
    mtm: MainThreadMarker,
}

impl Item {
    fn add(&mut self, menu: &NSMenu, entries: Vec<Entry>) {
        for entry in entries {
            match entry {
                Entry::Item { label, check, pick } => {
                    // SAFETY: `pick:` is the selector `PickTarget` defines.
                    let item = unsafe {
                        NSMenuItem::initWithTitle_action_keyEquivalent(
                            NSMenuItem::alloc(self.mtm),
                            &NSString::from_str(&label),
                            Some(sel!(pick:)),
                            &NSString::new(),
                        )
                    };
                    // SAFETY: the target implements `pick:` with the `(id sender)` signature
                    // AppKit calls it with, and `Item` keeps it alive as long as the menu.
                    unsafe { item.setTarget(Some(&self.target)) };
                    item.setTag(isize::try_from(self.picks.len()).unwrap_or(isize::MAX));
                    item.setState(match check {
                        Check::On => NSControlStateValueOn,
                        Check::Off | Check::Plain => NSControlStateValueOff,
                    });
                    self.picks.push(pick);
                    menu.addItem(&item);
                }
                Entry::Submenu { label, entries } => {
                    let title = NSString::from_str(&label);
                    let submenu = NSMenu::new(self.mtm);
                    submenu.setTitle(&title);
                    self.add(&submenu, entries);
                    let item = NSMenuItem::new(self.mtm);
                    item.setTitle(&title);
                    item.setSubmenu(Some(&submenu));
                    menu.addItem(&item);
                }
                Entry::Separator => menu.addItem(&NSMenuItem::separatorItem(self.mtm)),
            }
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}

/// The registered shortcuts, by the id `global-hotkey` reports them with.
struct Keys {
    manager: Option<GlobalHotKeyManager>,
    bound: Vec<(u32, Shortcut, HotKey)>,
    /// What `bound` was registered from, so an unrelated settings save does not re-register.
    applied: Option<HotkeySettings>,
}

struct Inner {
    item: RefCell<Item>,
    keys: RefCell<Keys>,
}

/// Main-thread owner of the status item and the shortcuts; `None` off the main thread.
pub(crate) struct MenuBar(Option<Rc<Inner>>);

impl MenuBar {
    /// Put the status item in the menu bar and listen for its picks and for shortcut presses.
    pub(crate) fn install(shell: Shell, cx: &mut App) -> Self {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("the status item must be installed on the main thread");
            return Self(None);
        };
        let (picked, mut picks) = unbounded_channel();
        let target = PickTarget::alloc(mtm).set_ivars(picked);
        // SAFETY: `init` is NSObject's designated initializer, sent to the superclass of a
        // freshly allocated object whose ivars are set.
        let target: Retained<PickTarget> = unsafe { msg_send![super(target), init] };
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            let title = NSString::from_str("clash-zone");
            match NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("network"),
                Some(&title),
            ) {
                Some(image) => {
                    image.setTemplate(true);
                    button.setImage(Some(&image));
                }
                // No such symbol on this system: a text item beats an invisible one.
                None => button.setTitle(&title),
            }
        }
        let manager = GlobalHotKeyManager::new()
            .inspect_err(|error| tracing::warn!(%error, "global shortcuts are unavailable"))
            .ok();
        let (pressed, mut presses) = unbounded_channel();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state() == HotKeyState::Pressed {
                let _ = pressed.send(event.id());
            }
        }));
        let inner = Rc::new(Inner {
            item: RefCell::new(Item {
                item,
                target,
                picks: Vec::new(),
                mtm,
            }),
            keys: RefCell::new(Keys {
                manager,
                bound: Vec::new(),
                applied: None,
            }),
        });
        let (on_pick, picker) = (Rc::clone(&inner), shell.clone());
        cx.spawn(async move |cx| {
            while let Some(tag) = picks.recv().await {
                let pick = usize::try_from(tag)
                    .ok()
                    .and_then(|tag| on_pick.item.borrow().picks.get(tag).cloned());
                if let Some(pick) = pick {
                    cx.update(|cx| match pick {
                        Pick::Show => picker.show(cx),
                        Pick::Quit => picker.quit(cx),
                        Pick::Run(command) => picker.commands.send(command),
                    });
                }
            }
        })
        .detach();
        let on_press = Rc::clone(&inner);
        cx.spawn(async move |cx| {
            while let Some(id) = presses.recv().await {
                let shortcut = on_press
                    .keys
                    .borrow()
                    .bound
                    .iter()
                    .find(|(bound, ..)| *bound == id)
                    .map(|(_, shortcut, _)| *shortcut);
                if let Some(shortcut) = shortcut {
                    cx.update(|cx| match shortcut {
                        Shortcut::ToggleWindow => shell.toggle(cx),
                        Shortcut::ToggleSystemProxy => {
                            let next = match shell.store.read(cx).system_proxy {
                                Some(Switch::On) => Switch::Off,
                                Some(Switch::Off) | None => Switch::On,
                            };
                            shell.commands.send(Command::SetSystemProxy(next));
                        }
                    });
                }
            }
        })
        .detach();
        Self(Some(inner))
    }

    /// Rebuild the menu from what the worker reported.
    pub(crate) fn show(&self, state: &TrayState) {
        if let Some(inner) = &self.0 {
            let mut item = inner.item.borrow_mut();
            item.picks.clear();
            let menu = NSMenu::new(item.mtm);
            item.add(&menu, state.entries());
            item.item.setMenu(Some(&menu));
        }
    }

    /// Register the shortcuts `settings` set, replacing the ones registered before.
    pub(crate) fn bind_shortcuts(&self, settings: &HotkeySettings) {
        let Some(inner) = &self.0 else {
            return;
        };
        let mut keys = inner.keys.borrow_mut();
        let Keys {
            manager,
            bound,
            applied,
        } = &mut *keys;
        match (manager.as_ref(), applied.as_ref() == Some(settings)) {
            (Some(manager), false) => {
                let previous: Vec<HotKey> = bound.iter().map(|(_, _, hotkey)| *hotkey).collect();
                let _ = manager.unregister_all(&previous);
                *bound = Shortcut::bound(settings)
                    .into_iter()
                    .filter_map(|(shortcut, accelerator)| {
                        let registered = accelerator
                            .parse::<HotKey>()
                            .map_err(|error| error.to_string())
                            .and_then(|hotkey| {
                                manager
                                    .register(hotkey)
                                    .map(|()| hotkey)
                                    .map_err(|error| error.to_string())
                            });
                        match registered {
                            Ok(hotkey) => Some((hotkey.id(), shortcut, hotkey)),
                            Err(error) => {
                                tracing::warn!(%accelerator, %error, "shortcut not registered");
                                None
                            }
                        }
                    })
                    .collect();
                *applied = Some(settings.clone());
            }
            (Some(_), true) | (None, _) => {}
        }
    }
}
