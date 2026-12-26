//! Wayland: hold gestures (`zwp_pointer_gesture_hold_v1`) on winit's connection, with an event queue of our own.
//!
//! winit owns the connection and reads the socket; libwayland sorts the events of our objects into our queue, which
//! [`take`] empties once per frame (never blocks, never reads). For that we bind the seat a second time and take a
//! pointer of our own: the hold gesture is created from a `wl_pointer`, and winit does not give out its own. All
//! events of that pointer are ignored.
//!
//! Nothing here blocks: the registry answers arrive with the following frames.

use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::sync::Mutex;
use wayland_client::protocol::{wl_pointer::WlPointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_hold_v1::{self, ZwpPointerGestureHoldV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};

/// The version of `zwp_pointer_gestures_v1` that brought the hold gesture.
const HOLD_VERSION: u32 = 3;
/// `wl_seat` version 3 brings `wl_pointer.release` and no further events (those come with version 5).
const SEAT_VERSION: u32 = 3;

struct Seat {
    seat: wl_seat::WlSeat,
    pointer: Option<WlPointer>,
    hold: Option<ZwpPointerGestureHoldV1>,
}

#[derive(Default)]
struct State {
    gestures: Option<ZwpPointerGesturesV1>,
    seats: Vec<Seat>,
    /// hold gestures begun and not yet taken
    begun: u32,
}

impl State {
    /// A hold gesture for every pointer that has none yet (the globals arrive in any order).
    fn connect(&mut self, qh: &QueueHandle<Self>) {
        let Some(gestures) = &self.gestures else { return };
        for s in &mut self.seats {
            if let (Some(pointer), None) = (&s.pointer, &s.hold) {
                s.hold = Some(gestures.get_hold_gesture(pointer, qh, ()));
                if super::trace() {
                    eprintln!("scroll: wayland hold gestures available");
                }
            }
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };
        match interface.as_str() {
            "wl_seat" => {
                let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(SEAT_VERSION), qh, ());
                state.seats.push(Seat { seat, pointer: None, hold: None });
            }
            "zwp_pointer_gestures_v1" if state.gestures.is_none() => {
                if version >= HOLD_VERSION {
                    state.gestures = Some(registry.bind::<ZwpPointerGesturesV1, _, _>(name, HOLD_VERSION, qh, ()));
                    state.connect(qh);
                } else if super::trace() {
                    eprintln!("scroll: wayland pointer gestures version {version}, no hold gesture (needs {HOLD_VERSION})");
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event else { return };
        let Some(s) = state.seats.iter_mut().find(|s| &s.seat == seat) else { return };
        match (caps.contains(wl_seat::Capability::Pointer), s.pointer.is_some()) {
            (true, false) => {
                s.pointer = Some(seat.get_pointer(qh, ()));
                state.connect(qh);
            }
            // the last pointing device went away: its objects are dead, a new device gets new ones
            (false, true) => {
                if let Some(hold) = s.hold.take() {
                    hold.destroy();
                }
                if let Some(pointer) = s.pointer.take() {
                    if pointer.version() >= 3 {
                        pointer.release();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(_: &mut Self, _: &WlPointer, _: <WlPointer as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpPointerGesturesV1, ()> for State {
    fn event(_: &mut Self, _: &ZwpPointerGesturesV1, _: <ZwpPointerGesturesV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpPointerGestureHoldV1, ()> for State {
    fn event(state: &mut Self, _: &ZwpPointerGestureHoldV1, event: zwp_pointer_gesture_hold_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwp_pointer_gesture_hold_v1::Event::Begin { fingers, .. } = event {
            state.begun += 1;
            if super::trace() {
                eprintln!("scroll: wayland hold begin fingers={fingers}");
            }
        }
    }
}

struct Listener {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);
static INSTALLED: std::sync::Once = std::sync::Once::new();

pub fn install(display: &impl HasDisplayHandle) {
    INSTALLED.call_once(|| {
        let Ok(handle) = display.display_handle() else { return };
        let RawDisplayHandle::Wayland(wayland) = handle.as_raw() else {
            if super::trace() {
                eprintln!("scroll: no wayland session, no touch signal");
            }
            return;
        };
        // SAFETY: the pointer is winit's live `wl_display`; winit keeps the connection for the life of the event
        // loop, and the listener is only used from frames of that loop. As a guest the backend never closes it.
        let backend = unsafe { wayland_backend::client::Backend::from_foreign_display(wayland.display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let queue = connection.new_event_queue::<State>();
        let _registry = connection.display().get_registry(&queue.handle(), ());
        let _ = connection.flush();
        *LISTENER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Listener { connection, queue, state: State::default() });
    });
}

pub fn take() -> bool {
    let mut guard = LISTENER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(listener) = guard.as_mut() else { return false };
    if let Err(e) = listener.queue.dispatch_pending(&mut listener.state) {
        if super::trace() {
            eprintln!("scroll: wayland listener ended: {e}");
        }
        *guard = None;
        return false;
    }
    // the answers to the globals (bind, get_pointer, get_hold_gesture) leave with this
    let _ = listener.connection.flush();
    std::mem::take(&mut listener.state.begun) > 0
}
