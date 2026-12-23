//! ⌃ with an arrow key, for the Mac that's opened up. macOS keeps those for itself, to go
//! from one space to the next and to Mission Control, so pressed over another Mac's picture
//! they'd move this one. Here they're caught ahead of the system, by a tap that lets every
//! other key through: ⌘Tab, ⌘Space and a swipe on the trackpad go on being this Mac's, which
//! is the way back out. ⌃⌥ with a number is caught too: it goes to that screen of the Mac.
//!
//! It takes Accessibility on this Mac, as every way to have those keys does. The tap is there
//! only while a Mac is opened up and the app is the one in front.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::ptr::NonNull;
use std::rc::Rc;

use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventMask, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};
use remotemac::core::wire::InputEvent;
use remotemac::macos::input::is_injected;
use remotemac::macos::view::SystemKeyTap;

/// The modifiers that make a shortcut another one, as an event's flags have them. (The Fn and
/// keypad bits are set on every arrow key, and mean nothing here.)
const SHIFT: u32 = 1 << 17;
const CONTROL: u32 = 1 << 18;
const OPTION: u32 = 1 << 19;
const COMMAND: u32 = 1 << 20;
const MODIFIERS: u32 = SHIFT | CONTROL | OPTION | COMMAND;

/// The key codes of ← → ↓ ↑.
const ARROWS: std::ops::RangeInclusive<u16> = 123..=126;
/// The key codes of 1 to 4: as many screens as a Mac has at most.
const NUMBERS: [u16; 4] = [18, 19, 20, 21];

/// What a key that was caught is for.
#[derive(Clone, PartialEq, Debug)]
pub enum Caught {
    /// To go to the Mac that's opened up.
    Send(InputEvent),
    /// To show this screen of it, by its number: 0 for its desktop.
    Screen(u8),
}

/// A key going down or up, as the system tells of it.
#[derive(Clone, Copy, Debug)]
struct Press {
    code: u16,
    down: bool,
    is_repeat: bool,
    modifiers: u32,
}

/// The keys caught that are still down. One is caught whole: its repeats and its way up are
/// kept from this Mac even once ⌃ has been let go of.
#[derive(Default)]
struct Held(Vec<u16>);

impl Held {
    /// What becomes of a key: `None` leaves it to this Mac, and `Some(None)` keeps it from
    /// it with nothing to do.
    fn take(&mut self, press: Press) -> Option<Option<Caught>> {
        let Press { code, down, .. } = press;
        let with = press.modifiers & MODIFIERS;
        let number = NUMBERS.iter().position(|n| *n == code);
        let ours = match number {
            Some(_) => with == CONTROL | OPTION,
            None => ARROWS.contains(&code) && with == CONTROL,
        };
        let held = self.0.iter().position(|held| *held == code);
        match (down, held) {
            (true, None) if !ours || press.is_repeat => return None,
            (true, None) => self.0.push(code),
            (true, Some(_)) => {}
            (false, Some(at)) => {
                self.0.remove(at);
            }
            (false, None) => return None,
        }
        Some(match number {
            Some(number) => (down && held.is_none()).then_some(Caught::Screen(number as u8)),
            None => Some(Caught::Send(InputEvent::Key {
                code,
                down,
                is_repeat: press.is_repeat,
                modifiers: press.modifiers,
            })),
        })
    }
}

struct Tap {
    port: CFRetained<CFMachPort>,
    source: Option<CFRetained<CFRunLoopSource>>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        CGEvent::tap_enable(&self.port, false);
        if let (Some(source), Some(main)) = (&self.source, CFRunLoop::main()) {
            // SAFETY: the mode is Core Foundation's constant.
            main.remove_source(Some(source), unsafe { kCFRunLoopCommonModes });
        }
        self.port.invalidate();
    }
}

type Handler = Rc<dyn Fn(Caught)>;

// The main thread's, where the tap is made and called.
thread_local! {
    static TAP: RefCell<Option<Tap>> = const { RefCell::new(None) };
    static HELD: RefCell<Held> = RefCell::default();
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
    /// The tap's callback is running, so the tap can't be taken down just now.
    static CALLING: Cell<bool> = const { Cell::new(false) };
}

/// Who hears of the keys caught.
pub fn set_handler(handler: impl Fn(Caught) + 'static) {
    HANDLER.set(Some(Rc::new(handler)));
}

/// Catches the keys from now on, or leaves them be. Asked for without Accessibility it does
/// nothing, so it's asked for again as long as it's wanted. Main thread.
pub fn catch(on: bool) {
    if CALLING.get() || TAP.with_borrow(Option::is_some) == on {
        return;
    }
    if !on {
        TAP.take();
        HELD.take();
        return;
    }
    if !SystemKeyTap::is_permitted() {
        return;
    }
    let mask: CGEventMask = (1 << CGEventType::KeyDown.0) | (1 << CGEventType::KeyUp.0);
    // SAFETY: the callback is `pressed`, written for this, and takes nothing from the pointer.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(pressed),
            std::ptr::null_mut(),
        )
    };
    let Some(port) = port else { return };
    let source = CFMachPort::new_run_loop_source(None, Some(&port), 0);
    if let Some(main) = CFRunLoop::main() {
        // SAFETY: the mode is Core Foundation's constant.
        main.add_source(source.as_deref(), unsafe { kCFRunLoopCommonModes });
    }
    CGEvent::tap_enable(&port, true);
    TAP.set(Some(Tap { port, source }));
}

/// The tap's callback: null keeps the event from this Mac.
///
/// # Safety
/// For Core Graphics to call, with an event that lives at least as long as the call.
unsafe extern "C-unwind" fn pressed(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: as above.
    let key = unsafe { event.as_ref() };
    CALLING.set(true);
    // A panic can't be let into Core Graphics: the key is this Mac's then.
    let kept = std::panic::catch_unwind(AssertUnwindSafe(|| keep(kind, key))).unwrap_or(false);
    CALLING.set(false);
    if kept {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

fn keep(kind: CGEventType, event: &CGEvent) -> bool {
    // The system turns off a tap it had to wait for.
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        TAP.with_borrow(|tap| {
            if let Some(tap) = tap {
                CGEvent::tap_enable(&tap.port, true);
            }
        });
        return false;
    }
    let down = kind == CGEventType::KeyDown;
    // What this Mac, shared, was sent by another isn't sent on.
    if !(down || kind == CGEventType::KeyUp) || is_injected(event) {
        return false;
    }
    let field = |field| CGEvent::integer_value_field(Some(event), field);
    let press = Press {
        code: field(CGEventField::KeyboardEventKeycode) as u16,
        down,
        is_repeat: field(CGEventField::KeyboardEventAutorepeat) != 0,
        modifiers: CGEvent::flags(Some(event)).0 as u32,
    };
    let Some(caught) = HELD.with_borrow_mut(|held| held.take(press)) else {
        return false;
    };
    let handler = HANDLER.with_borrow(Option::clone);
    if let (Some(caught), Some(handler)) = (caught, handler) {
        handler(caught);
    }
    true
}

#[cfg(test)]
mod tests {
    use objc2_core_graphics::CGEventFlags;

    use super::*;

    /// The Fn and keypad bits every arrow key has.
    const ARROW: u32 = (1 << 23) | (1 << 21);
    const LEFT: u16 = 123;

    fn press(code: u16, down: bool, modifiers: u32) -> Press {
        Press {
            code,
            down,
            is_repeat: false,
            modifiers,
        }
    }

    #[test]
    fn only_control_with_an_arrow_goes_to_the_other_mac() {
        let mut held = Held::default();
        let sent = held.take(press(LEFT, true, CONTROL | ARROW));
        let event = InputEvent::Key {
            code: LEFT,
            down: true,
            is_repeat: false,
            // As it was pressed: the other Mac's own shortcut wants the Fn bit there.
            modifiers: CONTROL | ARROW,
        };
        assert_eq!(sent, Some(Some(Caught::Send(event))));
        assert!(held.take(press(LEFT, false, CONTROL | ARROW)).is_some());
        // An arrow by itself or with anything else, ⌘Tab, ⌘Space, ⌃ with a letter.
        for (code, modifiers) in [
            (LEFT, ARROW),
            (LEFT, COMMAND | ARROW),
            (LEFT, CONTROL | OPTION | ARROW),
            (LEFT, CONTROL | SHIFT | ARROW),
            (48, COMMAND),
            (49, COMMAND),
            (0, CONTROL),
            (NUMBERS[0], CONTROL),
        ] {
            assert_eq!(held.take(press(code, true, modifiers)), None, "{code}");
            assert_eq!(held.take(press(code, false, modifiers)), None, "{code}");
        }
    }

    /// Events of the system's own kind, made here and handed over rather than posted.
    #[test]
    fn what_the_system_hands_over_is_read_and_told_of() {
        let heard: Rc<RefCell<Vec<Caught>>> = Rc::default();
        let hears = heard.clone();
        set_handler(move |caught| hears.borrow_mut().push(caught));
        let event = |code: u16, down: bool, modifiers: u32| {
            let event = CGEvent::new_keyboard_event(None, code, down).expect("an event");
            CGEvent::set_flags(Some(&event), CGEventFlags(u64::from(modifiers)));
            event
        };
        let (down, up) = (CGEventType::KeyDown, CGEventType::KeyUp);
        assert!(keep(down, &event(LEFT, true, CONTROL | ARROW)));
        assert!(keep(up, &event(LEFT, false, CONTROL | ARROW)));
        assert!(keep(down, &event(NUMBERS[2], true, CONTROL | OPTION)));
        assert!(keep(up, &event(NUMBERS[2], false, CONTROL | OPTION)));
        // ⌘Tab is this Mac's.
        assert!(!keep(down, &event(48, true, COMMAND)));
        assert!(!keep(CGEventType::FlagsChanged, &event(59, true, CONTROL)));
        let heard = heard.borrow();
        assert_eq!(heard.len(), 3, "{heard:?}");
        assert!(matches!(
            heard[0],
            Caught::Send(InputEvent::Key { code: LEFT, down: true, modifiers, .. })
                if modifiers & CONTROL != 0
        ));
        assert_eq!(heard[2], Caught::Screen(2));
    }

    #[test]
    fn a_key_thats_caught_is_caught_until_its_up() {
        let mut held = Held::default();
        assert!(held.take(press(LEFT, true, CONTROL | ARROW)).is_some());
        let repeat = Press {
            is_repeat: true,
            ..press(LEFT, true, ARROW)
        };
        // ⌃ was let go of first.
        assert!(held.take(repeat).is_some());
        assert!(held.take(press(LEFT, false, ARROW)).is_some());
        // And one that was this Mac's when it went down stays so.
        assert_eq!(held.take(press(LEFT, true, ARROW)), None);
        let repeat = Press {
            modifiers: CONTROL | ARROW,
            ..repeat
        };
        assert_eq!(held.take(repeat), None);
        assert_eq!(held.take(press(LEFT, false, CONTROL | ARROW)), None);
    }

    #[test]
    fn control_option_and_a_number_is_a_screen_once() {
        let mut held = Held::default();
        let with = CONTROL | OPTION;
        assert_eq!(
            held.take(press(NUMBERS[1], true, with)),
            Some(Some(Caught::Screen(1)))
        );
        let repeat = Press {
            is_repeat: true,
            ..press(NUMBERS[1], true, with)
        };
        assert_eq!(held.take(repeat), Some(None));
        assert_eq!(held.take(press(NUMBERS[1], false, with)), Some(None));
    }
}
