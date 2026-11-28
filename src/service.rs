//! Keeps a route alive in the background.
//!
//! The app asks for a route once. From then on a worker thread owns it: it starts
//! the route, notices when a device goes away, and tries again every couple of
//! seconds until the device is back. This keeps working while the window is hidden.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::engine::{self, RouteConfig, RouteInfo, Router, Stats};

/// How often a wanted route that is not running is tried again.
const RETRY: Duration = Duration::from_secs(2);

/// A route that is running right now.
#[derive(Clone)]
pub struct Running {
    pub info: RouteInfo,
    pub stats: Arc<Stats>,
}

/// What the worker is doing, for display.
#[derive(Clone, Default)]
pub struct State {
    /// True from `start` until `stop`, whether or not the route is up.
    pub wanted: bool,
    /// Set while the route is up.
    pub running: Option<Running>,
    /// Why the last attempt failed, while the route is wanted but not up.
    pub error: Option<String>,
}

enum Command {
    Start(RouteConfig),
    Stop,
    Shutdown,
}

/// Handle to the worker thread. Dropping it stops the route and the thread.
pub struct Service {
    commands: Sender<Command>,
    state: Arc<Mutex<State>>,
    worker: Option<JoinHandle<()>>,
}

impl Service {
    /// `on_change` is called from the worker thread whenever the state changes, so a
    /// user interface can redraw.
    pub fn new(on_change: impl Fn() + Send + 'static) -> Self {
        let (commands, inbox) = mpsc::channel::<Command>();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();

        let worker = std::thread::Builder::new()
            .name("route-service".into())
            .spawn(move || {
                // The route lives and dies on this thread; audio streams are not
                // moved between threads.
                let mut wanted: Option<RouteConfig> = None;
                let mut router: Option<Router> = None;
                loop {
                    let mut attempt = false;
                    match inbox.recv_timeout(RETRY) {
                        Ok(Command::Start(cfg)) => {
                            router = None;
                            wanted = Some(cfg);
                            attempt = true;
                        }
                        Ok(Command::Stop) => {
                            router = None;
                            wanted = None;
                            *shared.lock().unwrap() = State::default();
                            on_change();
                        }
                        Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            // A stream error means a device went away or was
                            // reconfigured. Let go of the route and start over.
                            if router.as_ref().is_some_and(|r| r.stats.stream_errors.load(Ordering::Relaxed) > 0) {
                                router = None;
                            }
                            attempt = wanted.is_some() && router.is_none();
                        }
                    }
                    if attempt {
                        let Some(cfg) = &wanted else { continue };
                        let next = match engine::start(cfg) {
                            Ok(r) => {
                                let running = Running { info: r.info.clone(), stats: r.stats.clone() };
                                router = Some(r);
                                State { wanted: true, running: Some(running), error: None }
                            }
                            Err(e) => State { wanted: true, running: None, error: Some(format!("{e:#}")) },
                        };
                        let mut state = shared.lock().unwrap();
                        let changed = state.running.is_some() != next.running.is_some() || state.error != next.error || !state.wanted;
                        *state = next;
                        drop(state);
                        if changed {
                            on_change();
                        }
                    }
                }
            })
            .expect("cannot start the route service thread");

        Service { commands, state, worker: Some(worker) }
    }

    /// Asks for this route. It starts as soon as its devices are available and comes
    /// back by itself after a device was unplugged.
    pub fn start(&self, cfg: RouteConfig) {
        self.state.lock().unwrap().wanted = true;
        let _ = self.commands.send(Command::Start(cfg));
    }

    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
