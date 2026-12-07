//! The settings protocol between the window and the worker, checked over every sequence of steps
//! up to a depth, and over long random ones.
//!
//! The window's side is the real code: [`Pending`] builds every save and [`Store`] takes in what
//! the worker reports. The worker's side is a model of `bridge::handle` and `bridge::worker`,
//! cited at each step. The channels between the two are queues, as both are FIFO.
//!
//! The specification is serial: a change sets the values its author changed, and nothing else,
//! when the worker takes it. A save sets what differs between the settings it was built on and
//! the ones it asks for; the tray (or a hotkey) sets the mode or the system proxy. A change the
//! worker refuses sets nothing.
//!
//! Every settings value in a run differs from [`on_disk`] only in the values the steps change
//! ([`Seen`]), so two runs that agree on those agree on everything the window and the worker do
//! next; the search keeps one run per such state.

use std::collections::{HashSet, VecDeque};

use mihomo_client::Mode;
use proptest::prelude::*;
use zone_core::{CoreState, Settings};

use super::{Draft, Pending};
use crate::{
    bridge::{Event, Remedy, SettingsChange},
    store::Store,
};

/// The settings the worker starts with: not the defaults, so a save built on them shows.
fn on_disk() -> Settings {
    let mut settings = Settings::default();
    settings.core.allow_lan = true;
    settings
}

fn running() -> CoreState {
    CoreState::Running {
        version: "1.19.34".into(),
    }
}

/// The values the steps change.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Seen {
    allow_lan: bool,
    show_exit_ip: bool,
    accent: Option<String>,
    mode: Mode,
    system_proxy: bool,
}

impl Seen {
    fn of(settings: &Settings) -> Self {
        Self {
            allow_lan: settings.core.allow_lan,
            show_exit_ip: settings.ui.show_exit_ip,
            accent: settings.ui.accent.clone(),
            mode: settings.core.mode,
            system_proxy: settings.system_proxy.enable,
        }
    }
}

/// One value an author sets.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Set {
    AllowLan(bool),
    ShowExitIp(bool),
    Accent(Option<String>),
    Mode(Mode),
    SystemProxy(bool),
}

impl Set {
    fn apply(&self, settings: &mut Settings) {
        match self {
            Self::AllowLan(on) => settings.core.allow_lan = *on,
            Self::ShowExitIp(on) => settings.ui.show_exit_ip = *on,
            Self::Accent(accent) => settings.ui.accent = accent.clone(),
            Self::Mode(mode) => settings.core.mode = *mode,
            Self::SystemProxy(on) => settings.system_proxy.enable = *on,
        }
    }

    /// What `next` sets over `base`, among the values the steps change.
    fn between(base: &Settings, next: &Settings) -> Vec<Self> {
        let (base, next) = (Seen::of(base), Seen::of(next));
        [
            (base.allow_lan != next.allow_lan).then_some(Self::AllowLan(next.allow_lan)),
            (base.show_exit_ip != next.show_exit_ip).then_some(Self::ShowExitIp(next.show_exit_ip)),
            (base.accent != next.accent).then(|| Self::Accent(next.accent.clone())),
            (base.mode != next.mode).then_some(Self::Mode(next.mode)),
            (base.system_proxy != next.system_proxy)
                .then_some(Self::SystemProxy(next.system_proxy)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

/// A command in the worker's queue.
#[derive(Debug, Clone)]
enum Order {
    /// `Command::SaveSettings`, and what it sets.
    Save {
        change: Box<SettingsChange>,
        sets: Vec<Set>,
    },
    /// `Command::SetMode` or `Command::SetSystemProxy`, from the tray or a hotkey.
    Tray(Set),
}

/// Whether the core takes a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Taken,
    Refused,
}

/// How the worker's start went (`Worker::start_session`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// A session started on the settings on disk.
    Session,
    /// The core did not start; the worker reported the settings on disk, then the failure.
    Failed,
    /// The core did not start and the settings file did not load: only the failure is reported.
    Unreadable,
}

const STARTS: [Start; 3] = [Start::Session, Start::Failed, Start::Unreadable];

/// What a step's save may come to.
#[derive(Debug, Clone, Copy)]
enum Asks {
    /// A click changes what the page shows, so it is saved once the window knows the settings.
    Change,
    /// Saving the drafts may change nothing.
    MaybeNothing,
}

/// What can happen next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// A switch on the settings page is clicked. It shows the settings changes build on
    /// (`pages::settings`) and asks for the opposite.
    ClickAllowLan,
    ClickShowExitIp,
    /// The accent's slider is dragged to one of two colors (`Draft::Accent`).
    Drag(u8),
    /// The drafts are saved: the wait ran out, a page was left, the window closed or the app
    /// quits (`AppView::flush`).
    Flush,
    /// The tray switches to global mode, or turns the system proxy on.
    TrayMode,
    TrayProxy,
    /// The worker takes the next command.
    Take(Outcome),
    /// The window takes in the next event.
    Deliver,
}

const STEPS: [Step; 10] = [
    Step::ClickAllowLan,
    Step::ClickShowExitIp,
    Step::Drag(0),
    Step::Drag(1),
    Step::Flush,
    Step::TrayMode,
    Step::TrayProxy,
    Step::Take(Outcome::Taken),
    Step::Take(Outcome::Refused),
    Step::Deliver,
];

impl Step {
    /// Whether the user or the tray takes this step, rather than the worker or the channel.
    const fn input(self) -> bool {
        match self {
            Self::ClickAllowLan
            | Self::ClickShowExitIp
            | Self::Drag(_)
            | Self::Flush
            | Self::TrayMode
            | Self::TrayProxy => true,
            Self::Take(_) | Self::Deliver => false,
        }
    }
}

fn color(index: u8) -> String {
    format!("#{index:02}{index:02}{index:02}")
}

/// The window, the worker, the two channels between them, and what the specification says.
#[derive(Debug, Clone)]
struct World {
    store: Store,
    pending: Pending,
    /// The settings in effect at the worker.
    worker: Settings,
    /// Whether the worker has a session. Without one, a save writes the file and starts one.
    session: bool,
    /// Whether the settings file loads; one that does not is replaced by the next save.
    readable: bool,
    orders: VecDeque<Order>,
    events: VecDeque<Event>,
    /// The saves the window sent whose answer it has not taken in yet, oldest first.
    sent: VecDeque<Settings>,
    /// Whether the window has taken in settings the worker reported.
    reported: bool,
    /// Whether the last news of the core the window took in is that it did not start.
    failed: bool,
    /// The settings in effect by the serial specification.
    spec: Settings,
    /// How many steps the user and the tray took.
    inputs: usize,
}

/// The events `Worker::publish_session` (bridge/worker.rs) sends about the settings, in order.
fn published(settings: &Settings) -> Vec<Event> {
    vec![
        Event::Core(running()),
        Event::Settings(Box::new(settings.clone())),
    ]
}

impl World {
    /// The worker after `start`. An unreadable file holds nothing; the save that replaces it
    /// holds what the window built on its defaults.
    fn start(start: Start) -> Self {
        let failed = Event::StartFailed("the core did not start".into(), Remedy::Settings);
        let (events, disk) = match start {
            Start::Session => (
                [Event::CoreReplaced]
                    .into_iter()
                    .chain(published(&on_disk()))
                    .collect(),
                on_disk(),
            ),
            Start::Failed => (
                VecDeque::from([Event::Settings(Box::new(on_disk())), failed]),
                on_disk(),
            ),
            Start::Unreadable => (VecDeque::from([failed]), Settings::default()),
        };
        Self {
            store: Store::default(),
            pending: Pending::default(),
            worker: disk.clone(),
            session: start == Start::Session,
            readable: start != Start::Unreadable,
            orders: VecDeque::new(),
            events,
            sent: VecDeque::new(),
            reported: false,
            failed: false,
            spec: disk,
            inputs: 0,
        }
    }

    /// `AppView::save`: the real [`Pending::save`], and the command it sends. A save is built
    /// once the window knows the settings, or knows the core did not start, and only then.
    fn save(&mut self, asks: Asks, edit: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let known = self.reported || self.failed;
        match (self.pending.save(&mut self.store, edit), known, asks) {
            (Some(change), true, Asks::Change | Asks::MaybeNothing) => {
                let sets = Set::between(&change.base, &change.next);
                self.sent.push_back(change.next.clone());
                self.orders.push_back(Order::Save {
                    change: Box::new(change),
                    sets,
                });
                Ok(())
            }
            (Some(_), false, Asks::Change | Asks::MaybeNothing) => {
                Err("a save was built before the worker reported the settings".into())
            }
            (None, true, Asks::Change) => {
                Err("a change was dropped though the window knows what it builds on".into())
            }
            (None, false, Asks::Change | Asks::MaybeNothing) | (None, true, Asks::MaybeNothing) => {
                Ok(())
            }
        }
    }

    /// The worker's answer to a command (`Worker::handle`, bridge/handle.rs).
    fn take(&mut self, outcome: Outcome) {
        let Some(order) = self.orders.pop_front() else {
            return;
        };
        match (order, self.session) {
            // The change onto the settings in effect, then `session.save_settings`: taken, or
            // the previous settings put back. Then the settings it led to, then `SaveAnswered`.
            (Order::Save { change, sets }, true) => {
                if outcome == Outcome::Taken {
                    self.worker = change.onto(&self.worker);
                    sets.iter().for_each(|set| set.apply(&mut self.spec));
                }
                self.events.extend(published(&self.worker));
                self.events.push_back(Event::SaveAnswered);
            }
            // No session: the change onto the file, or in place of a file that does not load, is
            // written and a session started, which may fail again.
            (Order::Save { change, sets }, false) => {
                self.worker = match self.readable {
                    true => change.onto(&self.worker),
                    false => change.next.clone(),
                };
                self.readable = true;
                sets.iter().for_each(|set| set.apply(&mut self.spec));
                match outcome {
                    Outcome::Taken => {
                        self.session = true;
                        self.events.push_back(Event::CoreReplaced);
                        self.events.extend(published(&self.worker));
                    }
                    Outcome::Refused => self.events.extend([
                        Event::Settings(Box::new(self.worker.clone())),
                        Event::StartFailed("the core did not start".into(), Remedy::Settings),
                    ]),
                }
                self.events.push_back(Event::SaveAnswered);
            }
            // `session.set_mode` or `session.set_system_proxy`, then `publish_session`; a
            // refusal is a notice.
            (Order::Tray(set), true) => {
                if outcome == Outcome::Taken {
                    set.apply(&mut self.worker);
                    set.apply(&mut self.spec);
                    self.events.extend(published(&self.worker));
                }
            }
            // "The core is not running."
            (Order::Tray(_), false) => {}
        }
    }

    /// The window takes in the next event, as `lib.rs`'s event loop does.
    fn deliver(&mut self) {
        let Some(event) = self.events.pop_front() else {
            return;
        };
        match &event {
            Event::Settings(_) => self.reported = true,
            Event::StartFailed(..) => self.failed = true,
            Event::Core(_) => self.failed = false,
            Event::SaveAnswered => {
                self.sent.pop_front();
            }
            _ => {}
        }
        self.store.apply(event);
    }

    /// Take `step`, then check what holds after every step.
    fn step(&mut self, step: Step) -> Result<(), String> {
        self.act(step)?;
        self.check()
    }

    fn act(&mut self, step: Step) -> Result<(), String> {
        self.inputs += usize::from(step.input());
        match step {
            Step::ClickAllowLan => {
                let on = !self.store.settings_to_change().core.allow_lan;
                self.save(Asks::Change, |settings| settings.core.allow_lan = on)
            }
            Step::ClickShowExitIp => {
                let on = !self.store.settings_to_change().ui.show_exit_ip;
                self.save(Asks::Change, |settings| settings.ui.show_exit_ip = on)
            }
            Step::Drag(index) => {
                self.pending.hold(Draft::Accent(Some(color(index))));
                Ok(())
            }
            Step::Flush => match self.pending.0.is_empty() {
                true => Ok(()),
                false => self.save(Asks::MaybeNothing, |_| {}),
            },
            Step::TrayMode => {
                self.orders.push_back(Order::Tray(Set::Mode(Mode::Global)));
                Ok(())
            }
            Step::TrayProxy => {
                self.orders.push_back(Order::Tray(Set::SystemProxy(true)));
                Ok(())
            }
            Step::Take(outcome) => {
                self.take(outcome);
                Ok(())
            }
            Step::Deliver => {
                self.deliver();
                Ok(())
            }
        }
    }

    /// What holds after every step.
    fn check(&self) -> Result<(), String> {
        let saves = self
            .store
            .unanswered
            .as_ref()
            .map_or(0, |unanswered| unanswered.saves as usize);
        let base = self.sent.back().unwrap_or(&self.store.settings);
        match (
            saves == self.sent.len(),
            self.store.settings_to_change() == base,
        ) {
            (true, true) => self.finished().settle(),
            (false, _) => Err(format!(
                "the store counts {saves} saves unanswered, the window sent {}",
                self.sent.len()
            )),
            (true, false) => Err("changes do not build on the last save sent".into()),
        }
    }

    /// The run carried on until nothing is left to do: the drafts saved, every command taken
    /// and every event delivered.
    fn finished(&self) -> Self {
        let mut world = self.clone();
        while !world.events.is_empty() {
            world.deliver();
        }
        // A save of the drafts here may be refused for being built too early; that is reported
        // by the step that makes it, not here.
        let _ = world.act(Step::Flush);
        while !(world.orders.is_empty() && world.events.is_empty()) {
            world.take(Outcome::Taken);
            while !world.events.is_empty() {
                world.deliver();
            }
        }
        world
    }

    /// What holds once nothing is left to do: the window shows what is in effect, and that is
    /// what the specification says.
    fn settle(&self) -> Result<(), String> {
        match (
            self.store.unanswered.is_none() && self.store.settings == self.worker,
            self.worker == self.spec,
        ) {
            (true, true) => Ok(()),
            (false, _) => Err(format!(
                "once all is answered the window shows {:?}, the worker has {:?}",
                Seen::of(&self.store.settings),
                Seen::of(&self.worker)
            )),
            (true, false) => Err(format!(
                "the worker ends with {:?}, the specification with {:?}",
                Seen::of(&self.worker),
                Seen::of(&self.spec)
            )),
        }
    }

    /// Everything a later step depends on, for the search to tell states apart.
    fn key(&self) -> impl std::hash::Hash + Eq + use<> {
        let reported = |event: &Event| match event {
            Event::Settings(settings) => Some(Seen::of(settings)),
            _ => None,
        };
        (
            (
                Seen::of(&self.store.settings),
                self.store
                    .unanswered
                    .as_ref()
                    .map(|unanswered| (unanswered.saves, Seen::of(&unanswered.last))),
                std::mem::discriminant(&self.store.startup),
                self.pending
                    .0
                    .iter()
                    .map(|draft| format!("{draft:?}"))
                    .collect::<Vec<_>>(),
            ),
            (Seen::of(&self.worker), self.session),
            self.orders
                .iter()
                .map(|order| match order {
                    Order::Save { change, sets } => (
                        Some((Seen::of(&change.base), Seen::of(&change.next))),
                        sets.clone(),
                    ),
                    Order::Tray(set) => (None, vec![set.clone()]),
                })
                .collect::<Vec<_>>(),
            self.events
                .iter()
                .map(|event| (std::mem::discriminant(event), reported(event)))
                .collect::<Vec<_>>(),
            (
                self.sent.iter().map(Seen::of).collect::<Vec<_>>(),
                (self.reported, self.failed, self.readable),
                Seen::of(&self.spec),
                self.inputs,
            ),
        )
    }
}

/// How many steps the user and the tray take in a run the search explores. The worker's answers
/// and the window's deliveries are not bounded: every interleaving of them, refusals included,
/// is explored until nothing is left in flight.
///
/// Three inputs are one more than any of the bugs fixed so far needs. With each fix undone, the
/// search finds the shortest run that breaks it: a save that put a tray change back
/// (`[Drag(0), TrayMode]`), a save built on the defaults before the settings were reported
/// (`[Deliver, Deliver, ClickAllowLan]`), a click dropped after a failed start on a settings file
/// that does not load (`[Deliver, ClickAllowLan]`), a second change built on the settings in
/// effect (`[Deliver, ClickAllowLan]`), and a count of unanswered saves that drifts
/// (`[Deliver, ClickAllowLan, ClickAllowLan]`). The search sees 11658 states in about 4 s.
const INPUTS: usize = 3;

/// Every run from each of the [`STARTS`] with up to [`INPUTS`] inputs, breadth first until no
/// state is new, one run per state. Returns how many states it saw, or the shortest run that
/// breaks a property.
fn search() -> Result<usize, String> {
    let mut seen = HashSet::new();
    let mut frontier: Vec<(World, Vec<Step>)> = STARTS
        .into_iter()
        .map(|start| (World::start(start), Vec::new()))
        .collect();
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for (world, path) in frontier {
            for step in STEPS
                .into_iter()
                .filter(|step| !step.input() || world.inputs < INPUTS)
            {
                let mut world = world.clone();
                let path = [path.as_slice(), &[step]].concat();
                world
                    .step(step)
                    .map_err(|broken| format!("{broken}\nafter {path:?}"))?;
                if seen.insert(world.key()) {
                    next.push((world, path));
                }
            }
        }
        frontier = next;
    }
    Ok(seen.len())
}

/// After every step of every run with up to [`INPUTS`] inputs: the store counts exactly the
/// saves in flight, a change builds on the last one sent, a save is built once the settings are
/// reported or the core is known not to have started, and only then; and carried on until
/// nothing is left to do, the window shows the settings in effect, which are the
/// specification's.
#[test]
fn every_sequence_of_saves_drafts_tray_changes_and_answers_keeps_the_protocol() {
    let states = search().unwrap_or_else(|broken| panic!("{broken}"));
    eprintln!("{states} states");
}

fn step() -> impl Strategy<Value = Step> {
    proptest::sample::select(STEPS.to_vec())
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        cases: 64,
        ..ProptestConfig::default()
    })]

    /// Runs of up to 80 steps, far more inputs than the search takes, with many changes in
    /// flight at once. Each step settles the whole run, so a run costs the square of its length.
    #[test]
    fn long_runs_keep_the_protocol(
        start in proptest::sample::select(STARTS.to_vec()),
        steps in proptest::collection::vec(step(), 1..80),
    ) {
        let mut world = World::start(start);
        for step in steps {
            world.step(step).map_err(TestCaseError::fail)?;
        }
    }
}
