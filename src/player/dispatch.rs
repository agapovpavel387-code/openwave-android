//! Platform-independent concurrency core for background playback.
//!
//! The Android app mutates playback state from two places: the Dioxus/UI thread (button
//! handlers, foreground event consumers) and raw tokio workers (background engine events and
//! media keys). Everything that mutates the controller or `Live` state goes through
//! [`with_ops`], a reentrant global lock, so two threads can never interleave a multi-step
//! operation (`advance` → queue commit → generation bump → load) or issue engine commands in a
//! different order than the state they publish.
//!
//! Foreground/background routing lives here too so the exact same logic that runs on Android can
//! be unit-tested on the host: one event is either delivered to the live UI consumer or applied
//! inline — never both. If the foreground consumer disappears (PlayerRoot remount, warm process
//! UI teardown), delivery falls back to the inline path and the caller logs
//! `event_dropped_ui_dead`; a remounted consumer rebinds a fresh receiver.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use tokio::sync::mpsc;

static OPS_LOCK: Mutex<()> = Mutex::new(());
thread_local! {
    static OPS_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Serialize a controller operation. Reentrant on the same thread (nested controller calls are
/// common); never hold across `.await` — wrap only the synchronous state transition.
pub(crate) fn with_ops<R>(f: impl FnOnce() -> R) -> R {
    let depth = OPS_DEPTH.with(|d| {
        let depth = d.get();
        d.set(depth.saturating_add(1));
        depth
    });
    let _guard = if depth == 0 {
        Some(OPS_LOCK.lock().unwrap_or_else(PoisonError::into_inner))
    } else {
        None
    };
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            OPS_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        }
    }
    let _pop = Pop;
    f()
}

/// One-shot idempotent boot gate (workers must be spawned exactly once).
#[derive(Default)]
pub(crate) struct BootGate(AtomicBool);

impl BootGate {
    pub(crate) const fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Returns `true` only for the first caller.
    pub(crate) fn enter(&self) -> bool {
        !self.0.swap(true, Ordering::SeqCst)
    }
}

/// Single-slot sender to the foreground UI consumer. A remounted UI calls [`bind`] to install a
/// fresh receiver; old receivers become dead and sends fail so the worker can fall back inline.
pub(crate) struct UiBridge<T> {
    tx: Mutex<Option<mpsc::UnboundedSender<T>>>,
}

impl<T> UiBridge<T> {
    pub(crate) const fn new() -> Self {
        Self {
            tx: Mutex::new(None),
        }
    }

    /// Install a fresh foreground consumer and return its receiver.
    pub(crate) fn bind(&self) -> mpsc::UnboundedReceiver<T> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.tx.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
        rx
    }

    /// Try to deliver `value` to the currently bound UI consumer. On failure the value is
    /// returned so the caller can apply it inline (no event is lost).
    pub(crate) fn send(&self, value: T) -> Result<(), T> {
        let sender = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match sender {
            Some(tx) => tx.send(value).map_err(|err| err.0),
            None => Err(value),
        }
    }
}

/// How one event was handled by [`route_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// Delivered to the live foreground UI consumer (applied there).
    Ui,
    /// App backgrounded or no UI consumer needed: applied inline by the raw worker.
    Background,
    /// App is foreground but the UI consumer is dead/missing: applied inline as a fallback.
    UiDeadFallback,
}

/// Route exactly one event. Foreground events go to the UI consumer when it is alive; otherwise
/// (background, missing receiver or a dead receiver) they are applied inline via `apply`.
/// `on_dead_ui` is called only in the [`Delivery::UiDeadFallback`] case (for diagnostics).
pub(crate) fn route_event<T>(
    foreground: bool,
    bridge: &UiBridge<T>,
    event: T,
    on_dead_ui: impl FnOnce(),
    apply: impl FnOnce(T),
) -> Delivery {
    if foreground {
        match bridge.send(event) {
            Ok(()) => Delivery::Ui,
            Err(event) => {
                on_dead_ui();
                apply(event);
                Delivery::UiDeadFallback
            }
        }
    } else {
        apply(event);
        Delivery::Background
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    #[test]
    fn with_ops_serializes_parallel_work_and_is_reentrant() {
        let counter = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let counter = counter.clone();
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        with_ops(|| {
                            let value = counter.load(Ordering::Relaxed);
                            std::thread::yield_now();
                            counter.store(value + 1, Ordering::Relaxed);
                            // Nested controller calls must not deadlock or double-lock.
                            with_ops(|| {
                                let value = counter.load(Ordering::Relaxed);
                                std::thread::yield_now();
                                counter.store(value + 1, Ordering::Relaxed);
                            });
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(counter.load(Ordering::Relaxed), 4 * 200 * 2);
    }

    #[test]
    fn boundary_advance_pause_and_resume_stay_in_engine_sync() {
        use std::sync::atomic::AtomicU8;
        const IDLE: u8 = 0;
        const LOADING: u8 = 1;
        const PLAYING: u8 = 2;
        const PAUSED: u8 = 3;

        // Two writers (raw background worker `advance` + UI `pause`/`resume`) mutate "Live" and
        // record the matching engine command. Every critical section must leave engine == live.
        let live = Arc::new(AtomicU8::new(PLAYING));
        let engine = Arc::new(AtomicU8::new(PLAYING));
        let advance_thread = {
            let (live, engine) = (live.clone(), engine.clone());
            std::thread::spawn(move || {
                for _ in 0..150 {
                    with_ops(|| {
                        live.store(LOADING, Ordering::Relaxed);
                        std::thread::yield_now();
                        engine.store(LOADING, Ordering::Relaxed); // command load
                        std::thread::yield_now();
                        live.store(PLAYING, Ordering::Relaxed);
                        engine.store(PLAYING, Ordering::Relaxed); // engine starts playing
                        assert_eq!(live.load(Ordering::Relaxed), engine.load(Ordering::Relaxed));
                    });
                }
            })
        };
        let pause_thread = {
            let (live, engine) = (live.clone(), engine.clone());
            std::thread::spawn(move || {
                for _ in 0..150 {
                    with_ops(|| {
                        match live.load(Ordering::Relaxed) {
                            PLAYING => {
                                engine.store(PAUSED, Ordering::Relaxed); // command pause
                                std::thread::yield_now();
                                live.store(PAUSED, Ordering::Relaxed);
                            }
                            PAUSED => {
                                engine.store(PLAYING, Ordering::Relaxed); // command play
                                std::thread::yield_now();
                                live.store(PLAYING, Ordering::Relaxed);
                            }
                            _ => {}
                        }
                        assert_eq!(live.load(Ordering::Relaxed), engine.load(Ordering::Relaxed));
                    });
                }
            })
        };
        advance_thread.join().unwrap();
        pause_thread.join().unwrap();
        assert!(matches!(
            live.load(Ordering::Relaxed),
            LOADING | PLAYING | PAUSED
        ));
        assert!(matches!(
            engine.load(Ordering::Relaxed),
            LOADING | PLAYING | PAUSED
        ));
        assert_eq!(
            live.load(Ordering::Relaxed),
            engine.load(Ordering::Relaxed),
            "after serialized ops Live and engine must agree (no stuck Playing/Paused split)"
        );
        assert_ne!(live.load(Ordering::Relaxed), IDLE);
    }

    #[test]
    fn boot_gate_is_idempotent() {
        let gate = BootGate::new();
        assert!(gate.enter());
        assert!(!gate.enter());
        assert!(!gate.enter());
        let shared = Arc::new(BootGate::new());
        let winners: usize = (0..8)
            .map(|_| {
                let gate = shared.clone();
                std::thread::spawn(move || usize::from(gate.enter()))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .sum();
        assert_eq!(winners, 1, "exactly one concurrent boot wins");
    }

    #[test]
    fn flip_between_foreground_and_background_applies_each_event_once() {
        let bridge = UiBridge::<u32>::new();
        let mut rx = bridge.bind();
        let mut applied = Vec::new();
        for i in 0..100 {
            let foreground = i % 2 == 0;
            let delivery = route_event(foreground, &bridge, i, || panic!("UI is alive"), |ev| {
                applied.push(ev);
            });
            assert_eq!(
                delivery,
                if foreground {
                    Delivery::Ui
                } else {
                    Delivery::Background
                }
            );
        }
        let mut delivered: Vec<u32> = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            delivered.push(ev);
        }
        assert_eq!(delivered.len() + applied.len(), 100);
        assert!(delivered.iter().all(|v| v % 2 == 0));
        assert!(applied.iter().all(|v| v % 2 == 1));
        delivered.sort_unstable();
        applied.sort_unstable();
        assert_eq!(delivered.len(), 50);
        assert_eq!(applied.len(), 50);
    }

    #[test]
    fn dead_ui_consumer_falls_back_then_rebinds() {
        let bridge = UiBridge::<u32>::new();
        let mut dead_rx = bridge.bind();
        drop(dead_rx);
        let mut applied = Vec::new();
        let mut dead_logs = 0;
        let delivery = route_event(
            true,
            &bridge,
            1,
            || dead_logs += 1,
            |ev| applied.push(ev),
        );
        assert_eq!(delivery, Delivery::UiDeadFallback);
        assert_eq!(applied, vec![1]);
        assert_eq!(dead_logs, 1);

        // Remount: a new consumer binds a fresh receiver; foreground events flow to it again.
        let mut fresh_rx = bridge.bind();
        let delivery = route_event(true, &bridge, 2, || panic!("UI alive"), |ev| {
            applied.push(ev)
        });
        assert_eq!(delivery, Delivery::Ui);
        assert_eq!(fresh_rx.try_recv().unwrap(), 2);
        assert_eq!(applied, vec![1]);

        // Missing consumer behaves like a dead one (never drops the event).
        let empty = UiBridge::<u32>::new();
        let delivery = route_event(true, &empty, 3, || dead_logs += 1, |ev| applied.push(ev));
        assert_eq!(delivery, Delivery::UiDeadFallback);
        assert_eq!(applied, vec![1, 3]);
        assert_eq!(dead_logs, 2);

        // Old receiver also dies when a new consumer rebinds.
        drop(fresh_rx);
        dead_rx = bridge.bind();
        drop(dead_rx);
        let delivery = route_event(true, &bridge, 4, || dead_logs += 1, |ev| {
            applied.push(ev)
        });
        assert_eq!(delivery, Delivery::UiDeadFallback);
        assert_eq!(applied, vec![1, 3, 4]);
    }
}
