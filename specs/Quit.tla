-------------------------------- MODULE Quit --------------------------------
(***************************************************************************)
(* Quitting clash-zone: the window on GPUI's main thread, the worker on    *)
(* its own tokio runtime, and the OS (signals, process exit).              *)
(*                                                                         *)
(* This proves properties of the model, not of the Rust code.  Each action *)
(* names the code it models; paths are under crates/zone-gui/src unless    *)
(* they name another crate.                                                *)
(*                                                                         *)
(* Granularity: a worker action runs from one await to the next, as tokio  *)
(* polls the worker's future.  A worker state in IoPcs is an await on I/O  *)
(* (a core start, a desktop tool, a network call), which may take any      *)
(* time.  Timeouts are not modelled as time: the quit handler's deadline   *)
(* (QUIT_LAST_RESORT, lib.rs:51) may expire only while the worker waits on *)
(* such I/O and has nothing quicker to do, and SIGNAL_GRACE only while the *)
(* window cannot act (WindowAnswersInTime).  That the quit handler keeps   *)
(* to its deadline is a test, not a property of this model                 *)
(* (bridge/tests/quit.rs).                                                 *)
(*                                                                         *)
(* Each Fix* constant is one fix commit; FALSE models the code before it,  *)
(* with the other fixes in place.                                          *)
(***************************************************************************)
EXTENDS Naturals, Sequences

CONSTANTS
    Fix6af416d,     \* signals taken over before the core starts (bridge.rs:139, stop.rs:71-87)
    FixD2f348a,     \* the stop has a channel of its own and drops the running turn (worker.rs:388-391)
    Fix7d6798e,     \* the worker writes the last save still queued when it stops (worker.rs:400-421)
    Fix6ef32e8,     \* a quit waits for Stopped (shell.rs:55-61, lib.rs:142), startup is raced
                    \* against the stop (worker.rs:313-317), a worker past the deadline is
                    \* abandoned (bridge.rs:194-254)
    SignalStops,    \* "ThroughWindow": a signal asks the window to quit, which stops the worker
                    \* once it has saved its drafts (the code now); "AtOnce": a signal also
                    \* stops the worker at once (the code before d9d7312)
    SignalFallback, \* a second signal, or SIGNAL_GRACE without the window acting, stops the
                    \* worker at once (the code now, stop.rs:116-131)
    WindowAnswersInTime,
                    \* a window that can act on a quit does so within SIGNAL_GRACE: the grace runs
                    \* out only while the main thread is stuck or its event loop is gone
    AcquireTakesPermitFirst,
                    \* tokio 1.54.1: an uncontended Mutex lock takes its permit before the coop
                    \* budget check (tokio src/sync/batch_semaphore.rs:652-667), so a turn
                    \* never yields between taking a command and entering Critical
    AbandonKillsCore,
                    \* an abandoned runtime ends within ABANDON_GRACE (bridge.rs:211) and drops
                    \* the task that owns the core, spawned kill_on_drop
                    \* (zone-core src/supervisor/managed.rs:210)
    MaxSignals,     \* SIGTERMs and SIGINTs the OS may deliver
    MaxEdits,       \* settings changes the user makes
    MaxSlow,        \* slow commands sent (an upload to WebDAV, handle.rs:379-385)
    MaxRestarts     \* backups imported, which restart the session (handle.rs:373-378)

ASSUME SignalStops \in {"AtOnce", "ThroughWindow"}

VARIABLES
    wpc,         \* where the worker is in worker::run
    crit,        \* who holds Critical (zone-core critical.rs): "free", "turn" or "stop"
    arr,         \* StopRequests::arrived of this turn: "wait", "queued" (for Critical) or "held"
    looping,     \* the worker's loop has begun (worker.rs:320)
    cur,         \* the save the current turn took off the queue, 0 if none
    session,     \* Worker::session is Some (worker.rs:43)
    held,        \* restart_session took the session out (worker.rs:130) and has not shut it down
    ended,       \* the worker's thread and runtime have ended (bridge.rs:130, 211)
    handlers,    \* SIGTERM and SIGINT are taken over (stop.rs:77-85)
    sig,         \* the signals: how many may still come (left), one delivered to tokio and not
                 \* seen yet (pending), and what they asked of the worker (stop): "none", "window"
                 \* (the window was asked; StopRequests::stop_at is the grace), or to stop at once
                 \* because the grace ran out ("grace") or a second signal came ("second")
    core,        \* the managed core: "none" or "running"
    proxy,       \* the desktop's proxy points at the core
    snapshot,    \* the restore file is on disk (zone-core src/sysproxy/guard.rs)
    wantProxy,   \* the settings turn the system proxy on at start
    disk,        \* the settings on disk: the version of the user's changes they hold
    lc,          \* the Lifecycle watch (stop.rs:25-34)
    queue,       \* the commands channel, window to worker
    events,      \* the events channel, worker to window: "quit" and "stopped"
    edits,       \* the version of the user's last change
    drafts,      \* the window holds drafts not saved yet (app/save.rs:49-52)
    ready,       \* the window has the worker's settings (store.rs:129-131)
    mpc,         \* where the main thread is
    abandonedIn, \* where the worker was when the quit handler's deadline expired
    extQuit,     \* the quit the app did not start (macOS Dock, a lost display) has happened
    slowLeft, restartsLeft

workerVars == <<wpc, crit, arr, looping, cur, session, held, ended>>
osVars == <<handlers, sig, core, proxy, snapshot, wantProxy, disk>>
windowVars == <<edits, drafts, ready, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>
vars == <<workerVars, osVars, lc, queue, events, windowVars>>

Save(v) == [k |-> "save", v |-> v]
Slow == [k |-> "slow", v |-> 0]
Restart == [k |-> "restart", v |-> 0]
QuitCommand == [k |-> "quit", v |-> 0]   \* before d2f348a the stop was a queued command

StartPcs == {"start", "launch", "proxyOn", "refresh"}
TurnPcs == {"idle", "saveAcquire", "saving", "saveAfter", "slow", "restartAcquire", "restartShutdown"}
IoCritical == {"launch", "proxyOn", "saving", "restartShutdown"}
IoShutdown == {"downProxy", "downCore"}
IoOther == {"refresh", "saveAfter", "slow"}
IoPcs == IoCritical \cup IoShutdown \cup IoOther

\* Every action but Exited needs the process to be there.
Alive == mpc # "exited"

\* Where a stop drops the worker's turn at its next await (worker.rs:313-317, 388-391).
\* Before 6ef32e8 the first start was not raced; before d2f348a nothing was.
Raceable ==
    /\ FixD2f348a
    /\ \/ wpc \in TurnPcs
       \/ wpc \in StartPcs /\ (Fix6ef32e8 \/ looping)

\* A stop the window asked for, or one a signal decided on: both outlive the `arrived` future
\* of a turn (the Lifecycle watch, StopRequests::stop_at).
StopAsked == lc # "Running" \/ sig.stop \in {"grace", "second"}
SignalWaiting == handlers /\ sig.pending

\* The worker's future polls `arrived` first (`biased`), so a turn moves on only when
\* `arrived` has nothing left to do.
TurnMayRun ==
    \/ ~Raceable
    \/ /\ arr # "held"
       /\ ~(arr = "wait" /\ (StopAsked \/ SignalWaiting))

\* Critical::enter, uncontended or queued (tokio's Mutex is fair).
Lock == IF crit = "free"
        THEN crit' = "stop" /\ arr' = "held"
        ELSE crit' = crit /\ arr' = "queued"

\* A critical step drops its guard; a waiting `arrived` gets it (FIFO).
Release == IF arr = "queued"
           THEN crit' = "stop" /\ arr' = "held"
           ELSE crit' = "free" /\ arr' = arr

\* The turn returns and the select! ends: `arrived` is dropped, giving back a permit it had.
EndTurn == crit' = "free" /\ arr' = "wait"

LastSave(q, otherwise) ==
    LET saves == SelectSeq(q, LAMBDA c: c.k = "save")
    IN IF saves = <<>> THEN otherwise ELSE saves[Len(saves)].v

-----------------------------------------------------------------------------
(* The worker *)

\* StopRequests::new before anything starts (bridge.rs:139, stop.rs:71-87). Before 6af416d
\* the handlers were taken only after start_session (see Refreshed).
RegisterSignals ==
    /\ Alive
    /\ wpc = "init"
    /\ wpc' = "start"
    /\ handlers' = Fix6af416d
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended>>
    /\ UNCHANGED <<sig, core, proxy, snapshot, wantProxy, disk, lc, queue, events, windowVars>>

\* start_session: Critical::enter, then Session::start spawns the core (worker.rs:99-101,
\* zone-core src/supervisor/managed.rs:197-211) and waits for it to be ready.
StartEnter ==
    /\ Alive
    /\ wpc = "start" /\ crit = "free" /\ TurnMayRun
    /\ wpc' = "launch" /\ crit' = "turn" /\ core' = "running"
    /\ UNCHANGED <<arr, looping, cur, session, held, ended>>
    /\ UNCHANGED <<handlers, sig, proxy, snapshot, wantProxy, disk, lc, queue, events, windowVars>>

\* The session keeps what it started, with no await between dropping the guard and keeping
\* it (worker.rs:99-105); the window then has the settings.
Keep ==
    /\ session' = TRUE /\ ready' = TRUE /\ wpc' = "refresh"
    /\ Release

Launched ==
    /\ Alive
    /\ wpc = "launch" /\ TurnMayRun
    /\ IF wantProxy
       THEN wpc' = "proxyOn" /\ UNCHANGED <<crit, arr, session, ready>>
       ELSE Keep
    /\ UNCHANGED <<looping, cur, held, ended, osVars, lc, queue, events>>
    /\ UNCHANGED <<edits, drafts, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* enable_system_proxy saves the snapshot, then applies (zone-core src/sysproxy/guard.rs:55-82).
ProxyApplied ==
    /\ Alive
    /\ wpc = "proxyOn" /\ TurnMayRun
    /\ snapshot' = TRUE /\ proxy' = TRUE
    /\ Keep
    /\ UNCHANGED <<looping, cur, held, ended, handlers, sig, core, wantProxy, disk, lc, queue, events>>
    /\ UNCHANGED <<edits, drafts, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* refresh_all after the start (worker.rs:108); the start turn ends (worker.rs:316).
Refreshed ==
    /\ Alive
    /\ wpc = "refresh" /\ TurnMayRun
    /\ wpc' = "idle" /\ looping' = TRUE
    /\ handlers' = (handlers \/ ~Fix6af416d)
    /\ EndTurn
    /\ UNCHANGED <<cur, session, held, ended, sig, core, proxy, snapshot, wantProxy, disk>>
    /\ UNCHANGED <<lc, queue, events, windowVars>>

\* commands.recv() hands the turn a save (worker.rs:333-335), handled at handle.rs:56-95. Once
\* it holds Critical (handle.rs:73), Session::save_settings writes the file before its first
\* await (handle.rs:74, zone-core src/session.rs:331).
TakeSave ==
    /\ Alive
    /\ wpc = "idle" /\ TurnMayRun
    /\ queue # <<>> /\ Head(queue).k = "save"
    /\ queue' = Tail(queue)
    /\ IF AcquireTakesPermitFirst
       THEN wpc' = "saving" /\ crit' = "turn" /\ disk' = Head(queue).v /\ UNCHANGED cur
       ELSE wpc' = "saveAcquire" /\ cur' = Head(queue).v /\ UNCHANGED <<crit, disk>>
    /\ UNCHANGED <<arr, looping, session, held, ended, handlers, sig, core, proxy, snapshot>>
    /\ UNCHANGED <<wantProxy, lc, events, windowVars>>

\* Critical::enter in the save (handle.rs:73), with a yield before it.
SaveAcquire ==
    /\ Alive
    /\ wpc = "saveAcquire" /\ crit = "free" /\ TurnMayRun
    /\ wpc' = "saving" /\ crit' = "turn" /\ disk' = cur /\ cur' = 0
    /\ UNCHANGED <<arr, looping, session, held, ended, handlers, sig, core, proxy, snapshot>>
    /\ UNCHANGED <<wantProxy, lc, queue, events, windowVars>>

\* The core and the desktop catch up with the saved settings (zone-core src/session.rs:333-369).
\* Then publish_session and return (handle.rs:86), or after_settings_change, which awaits
\* (handle.rs:87, 429-437).
Saved ==
    /\ Alive
    /\ wpc = "saving" /\ TurnMayRun
    /\ \/ wpc' = "idle" /\ EndTurn
       \/ wpc' = "saveAfter" /\ Release
    /\ UNCHANGED <<looping, cur, session, held, ended, osVars, lc, queue, events, windowVars>>

SaveAfterDone ==
    /\ Alive
    /\ wpc = "saveAfter" /\ TurnMayRun
    /\ wpc' = "idle" /\ EndTurn
    /\ UNCHANGED <<looping, cur, session, held, ended, osVars, lc, queue, events, windowVars>>

\* A command with no critical step that may take minutes (handle.rs:379-385).
TakeSlow ==
    /\ Alive
    /\ wpc = "idle" /\ TurnMayRun
    /\ queue # <<>> /\ Head(queue).k = "slow"
    /\ queue' = Tail(queue) /\ wpc' = "slow"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended, osVars, lc, events, windowVars>>

SlowDone ==
    /\ Alive
    /\ wpc = "slow" /\ TurnMayRun
    /\ wpc' = "idle" /\ EndTurn
    /\ UNCHANGED <<looping, cur, session, held, ended, osVars, lc, queue, events, windowVars>>

\* restart_session takes the session (worker.rs:130), then Critical::enter (worker.rs:131).
TakeRestart ==
    /\ Alive
    /\ wpc = "idle" /\ TurnMayRun
    /\ queue # <<>> /\ Head(queue).k = "restart"
    /\ queue' = Tail(queue)
    /\ session' = FALSE /\ held' = TRUE
    /\ IF AcquireTakesPermitFirst
       THEN wpc' = "restartShutdown" /\ crit' = "turn"
       ELSE wpc' = "restartAcquire" /\ crit' = crit
    /\ UNCHANGED <<arr, looping, cur, ended, osVars, lc, events, windowVars>>

RestartAcquire ==
    /\ Alive
    /\ wpc = "restartAcquire" /\ crit = "free" /\ TurnMayRun
    /\ wpc' = "restartShutdown" /\ crit' = "turn"
    /\ UNCHANGED <<arr, looping, cur, session, held, ended, osVars, lc, queue, events, windowVars>>

\* Session::shutdown restores the proxy and stops the core (worker.rs:132,
\* zone-core src/session.rs:373-380); then start_session again (worker.rs:134).
RestartShutdownDone ==
    /\ Alive
    /\ wpc = "restartShutdown" /\ TurnMayRun
    /\ proxy' = FALSE /\ snapshot' = FALSE /\ core' = "none" /\ held' = FALSE
    /\ wpc' = "start"
    /\ Release
    /\ UNCHANGED <<looping, cur, session, ended, handlers, sig, wantProxy, disk>>
    /\ UNCHANGED <<lc, queue, events, windowVars>>

\* Before d2f348a: the window's stop was Command::Quit, behind the commands queued before it.
TakeQuit ==
    /\ Alive
    /\ ~FixD2f348a
    /\ wpc = "idle"
    /\ queue # <<>> /\ Head(queue).k = "quit"
    /\ queue' = Tail(queue) /\ wpc' = "drain"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended, osVars, lc, events, windowVars>>

\* Before d2f348a: a signal, seen between turns, asked the window to quit.
SignalBetweenTurns ==
    /\ Alive
    /\ ~FixD2f348a
    /\ wpc = "idle" /\ SignalWaiting
    /\ sig' = [sig EXCEPT !.pending = FALSE] /\ events' = Append(events, "quit")
    /\ UNCHANGED <<workerVars, handlers, core, proxy, snapshot, wantProxy, disk, lc, queue>>
    /\ UNCHANGED windowVars

\* StopRequests::arrived (stop.rs:105-136). A stop the window or a signal asked for: wait for
\* Critical (stop.rs:135). A signal: ask the window to quit (stop.rs:126-127) and give it
\* SIGNAL_GRACE; a second one stops at once (stop.rs:125). Before d9d7312 a signal asked the
\* window and stopped at once.
ArriveRequest ==
    /\ Alive
    /\ Raceable /\ arr = "wait"
    /\ \/ /\ StopAsked
          /\ Lock
          /\ UNCHANGED <<sig, events>>
       \/ /\ SignalWaiting
          /\ CASE SignalStops = "AtOnce" ->
                    /\ sig' = [sig EXCEPT !.pending = FALSE]
                    /\ events' = Append(events, "quit")
                    /\ Lock
               [] sig.stop = "none" \/ ~SignalFallback ->
                    /\ sig' = [sig EXCEPT !.pending = FALSE, !.stop = "window"]
                    /\ events' = Append(events, "quit")
                    /\ UNCHANGED <<crit, arr>>
               [] OTHER ->
                    /\ sig' = [sig EXCEPT !.pending = FALSE, !.stop = "second"]
                    /\ UNCHANGED <<events, crit, arr>>
    /\ UNCHANGED <<wpc, looping, cur, session, held, ended>>
    /\ UNCHANGED <<handlers, core, proxy, snapshot, wantProxy, disk, lc, queue, windowVars>>

\* SIGNAL_GRACE runs out before the window stopped the worker: it stops at once
\* (stop.rs:116-121). Under WindowAnswersInTime only a window that cannot act lets it run out.
GraceRunsOut ==
    /\ Alive
    /\ SignalFallback /\ sig.stop = "window" /\ lc = "Running"
    /\ (mpc = "stuck" \/ ~WindowAnswersInTime)
    /\ sig' = [sig EXCEPT !.stop = "grace"]
    /\ UNCHANGED <<workerVars, handlers, core, proxy, snapshot, wantProxy, disk, lc, queue>>
    /\ UNCHANGED <<events, windowVars>>

\* The stop wins the select! (worker.rs:315, 390): the turn is dropped where it waits. A
\* session restart_session took out is dropped without its shutdown.
WorkerStop ==
    /\ Alive
    /\ Raceable /\ arr = "held"
    /\ wpc' = "drain" /\ crit' = "free" /\ arr' = "wait" /\ cur' = 0 /\ held' = FALSE
    /\ UNCHANGED <<looping, session, ended, osVars, lc, queue, events, windowVars>>

\* The last save still queued is written (worker.rs:404-421); then Session::shutdown
\* (worker.rs:423-425).
Drain ==
    /\ Alive
    /\ wpc = "drain"
    /\ IF Fix7d6798e
       THEN queue' = <<>> /\ disk' = LastSave(queue, disk)
       ELSE UNCHANGED <<queue, disk>>
    /\ wpc' = CASE session /\ proxy -> "downProxy"
                [] session /\ ~proxy -> "downCore"
                [] OTHER -> "stopped"
    /\ session' = FALSE
    /\ UNCHANGED <<crit, arr, looping, cur, held, ended>>
    /\ UNCHANGED <<handlers, sig, core, proxy, snapshot, wantProxy, lc, events, windowVars>>

\* disable_system_proxy restores, then deletes the snapshot (zone-core src/session.rs:374-378,
\* src/sysproxy/guard.rs:99-116).
DownProxy ==
    /\ Alive
    /\ wpc = "downProxy"
    /\ proxy' = FALSE /\ snapshot' = FALSE /\ wpc' = "downCore"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended>>
    /\ UNCHANGED <<handlers, sig, core, wantProxy, disk, lc, queue, events, windowVars>>

\* Supervisor::shutdown (zone-core src/session.rs:379).
DownCore ==
    /\ Alive
    /\ wpc = "downCore"
    /\ core' = "none" /\ wpc' = "stopped"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended>>
    /\ UNCHANGED <<handlers, sig, proxy, snapshot, wantProxy, disk, lc, queue, events, windowVars>>

\* Event::Stopped (worker.rs:426).
SendStopped ==
    /\ Alive
    /\ wpc = "stopped"
    /\ events' = Append(events, "stopped") /\ wpc' = "returned"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held, ended, osVars, lc, queue, windowVars>>

\* run returns, the runtime shuts down and the thread ends (bridge.rs:202-212); a core a
\* dropped task still owned is killed with it.
RuntimeEnds ==
    /\ Alive
    /\ wpc = "returned"
    /\ wpc' = "ended" /\ ended' = TRUE /\ core' = "none"
    /\ UNCHANGED <<crit, arr, looping, cur, session, held>>
    /\ UNCHANGED <<handlers, sig, proxy, snapshot, wantProxy, disk, lc, queue, events, windowVars>>

\* Abandoned: block_on stops polling the worker (bridge.rs:203-209) and the runtime drops every
\* task (bridge.rs:211), killing the core. The proxy and its snapshot stay.
RuntimeAbandoned ==
    /\ Alive
    /\ lc = "Abandoned" /\ wpc \notin {"ended", "gone"}
    /\ wpc' = "gone" /\ ended' = TRUE /\ core' = "none"
    /\ crit' = "free" /\ arr' = "wait" /\ session' = FALSE /\ held' = FALSE /\ cur' = 0
    /\ UNCHANGED <<looping, handlers, sig, proxy, snapshot, wantProxy, disk, lc, queue, events>>
    /\ UNCHANGED windowVars

Worker ==
    \/ RegisterSignals \/ StartEnter \/ Launched \/ ProxyApplied \/ Refreshed
    \/ TakeSave \/ SaveAcquire \/ Saved \/ SaveAfterDone \/ TakeSlow \/ SlowDone
    \/ TakeRestart \/ RestartAcquire \/ RestartShutdownDone \/ TakeQuit \/ SignalBetweenTurns
    \/ ArriveRequest \/ GraceRunsOut \/ WorkerStop \/ Drain \/ DownProxy \/ DownCore
    \/ SendStopped \/ RuntimeEnds \/ RuntimeAbandoned

-----------------------------------------------------------------------------
(* The main thread *)

\* The worker waits on I/O and has nothing quicker to do: only then can the deadline expire.
WorkerBlocked ==
    /\ wpc \in IoPcs
    /\ ~ENABLED ArriveRequest
    /\ ~ENABLED WorkerStop

Where(pc) == CASE pc \in IoCritical -> "critical"
               [] pc \in IoShutdown -> "shutdown"
               [] OTHER -> "other"

\* Shell::flush saves the drafts (shell.rs:45-50, app/save.rs:95-100).
Flush == IF drafts
         THEN queue' = Append(queue, Save(edits)) /\ drafts' = FALSE
         ELSE UNCHANGED <<queue, drafts>>

\* Commands::stop (bridge.rs:55-63); before d2f348a, Command::Quit.
AskStop == IF FixD2f348a
           THEN lc' = (IF lc = "Running" THEN "Stopping" ELSE lc) /\ UNCHANGED queue
           ELSE queue' = Append(queue, QuitCommand) /\ UNCHANGED lc

\* A click saves at once, with the drafts (app/save.rs:60-79).
Click ==
    /\ Alive
    /\ mpc = "running" /\ ready /\ edits < MaxEdits
    /\ edits' = edits + 1 /\ drafts' = FALSE
    /\ queue' = Append(queue, Save(edits + 1))
    /\ UNCHANGED <<workerVars, osVars, lc, events>>
    /\ UNCHANGED <<ready, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* A dragged slider hands over a draft (app/save.rs:83-92).
Drag ==
    /\ Alive
    /\ mpc = "running" /\ ready /\ edits < MaxEdits
    /\ edits' = edits + 1 /\ drafts' = TRUE
    /\ UNCHANGED <<workerVars, osVars, lc, queue, events>>
    /\ UNCHANGED <<ready, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* No draft came for SAVE_DELAY (app/save.rs:88-91).
DraftsDue ==
    /\ Alive
    /\ mpc = "running" /\ drafts
    /\ Flush
    /\ UNCHANGED <<workerVars, osVars, lc, events>>
    /\ UNCHANGED <<edits, ready, mpc, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* The tray's Quit (bridge/tray.rs:76-77, lib.rs:140) or the last window closed (lib.rs:110-114):
\* Shell::quit flushes (shell.rs:56), then stops the worker (shell.rs:60). Before 6ef32e8 it
\* was cx.quit(), straight to the quit handler.
QuitRequested ==
    IF Fix6ef32e8
    THEN Flush /\ mpc' = "quitStop"
    ELSE mpc' = "handler" /\ UNCHANGED <<queue, drafts>>

AppQuit ==
    /\ Alive
    /\ mpc = "running"
    /\ QuitRequested
    /\ UNCHANGED <<workerVars, osVars, lc, events>>
    /\ UNCHANGED <<edits, ready, abandonedIn, extQuit, slowLeft, restartsLeft>>

QuitStop ==
    /\ Alive
    /\ mpc = "quitStop"
    /\ AskStop /\ mpc' = "waitStopped"
    /\ UNCHANGED <<workerVars, osVars, events, edits, drafts, ready, abandonedIn, extQuit>>
    /\ UNCHANGED <<slowLeft, restartsLeft>>

\* The window's event loop (lib.rs:116-153): a quit asked for by the worker (lib.rs:140), and
\* Stopped, which ends the loop and quits the app (lib.rs:142, 152).
Receive ==
    /\ Alive
    /\ mpc \in {"running", "waitStopped"} /\ events # <<>>
    /\ events' = Tail(events)
    /\ CASE Head(events) = "quit" /\ mpc = "running" -> QuitRequested
         [] Head(events) = "stopped" /\ Fix6ef32e8 -> mpc' = "handler" /\ UNCHANGED <<queue, drafts>>
         [] OTHER -> UNCHANGED <<mpc, queue, drafts>>
    /\ UNCHANGED <<workerVars, osVars, lc, edits, ready, abandonedIn, extQuit, slowLeft, restartsLeft>>

\* A quit the app did not start: GPUI runs the quit handler, then the process ends.
ExternalQuit ==
    /\ Alive
    /\ ~extQuit /\ mpc \in {"running", "waitStopped"}
    /\ extQuit' = TRUE /\ mpc' = "handler"
    /\ UNCHANGED <<workerVars, osVars, lc, queue, events, edits, drafts, ready, abandonedIn>>
    /\ UNCHANGED <<slowLeft, restartsLeft>>

\* The quit handler (lib.rs:103-108): flush (lib.rs:104), then stop_within (lib.rs:105).
Handler ==
    /\ Alive
    /\ mpc = "handler"
    /\ Flush /\ mpc' = "handlerStop"
    /\ UNCHANGED <<workerVars, osVars, lc, events, edits, ready, abandonedIn, extQuit>>
    /\ UNCHANGED <<slowLeft, restartsLeft>>

\* stop_within asks the worker to stop (bridge.rs:231).
HandlerStop ==
    /\ Alive
    /\ mpc = "handlerStop"
    /\ AskStop /\ mpc' = "stopWithin"
    /\ UNCHANGED <<workerVars, osVars, events, edits, drafts, ready, abandonedIn, extQuit>>
    /\ UNCHANGED <<slowLeft, restartsLeft>>

\* The worker's thread ended: join it, return from the handler, and the process exits
\* (bridge.rs:232-250).
Joined ==
    /\ Alive
    /\ mpc \in {"stopWithin", "abandonWait"} /\ ended
    /\ mpc' = "exited"
    /\ UNCHANGED <<workerVars, osVars, lc, queue, events, edits, drafts, ready, abandonedIn>>
    /\ UNCHANGED <<extQuit, slowLeft, restartsLeft>>

\* QUIT_LAST_RESORT, less the time left for an abandoned runtime to end, runs out: abandon the
\* worker (bridge.rs:239-245). Before 6ef32e8 the
\* handler returned and the process exited.
Deadline ==
    /\ Alive
    /\ mpc = "stopWithin" /\ ~ended /\ WorkerBlocked
    /\ abandonedIn' = Where(wpc)
    /\ IF Fix6ef32e8
       THEN lc' = "Abandoned" /\ mpc' = "abandonWait"
       ELSE mpc' = "exited" /\ UNCHANGED lc
    /\ UNCHANGED <<workerVars, osVars, queue, events, edits, drafts, ready, extQuit>>
    /\ UNCHANGED <<slowLeft, restartsLeft>>

\* The abandoned runtime did not end by the deadline; the process exits anyway
\* (bridge.rs:244, 251).
GraceExpires ==
    /\ Alive
    /\ ~AbandonKillsCore
    /\ mpc = "abandonWait" /\ ~ended
    /\ mpc' = "exited"
    /\ UNCHANGED <<workerVars, osVars, lc, queue, events, edits, drafts, ready, abandonedIn>>
    /\ UNCHANGED <<extQuit, slowLeft, restartsLeft>>

\* The main thread blocks for good, or its event loop (lib.rs:116-153) is gone: the window acts on
\* nothing more, a quit included.
WindowHangs ==
    /\ Alive
    /\ mpc = "running"
    /\ mpc' = "stuck"
    /\ UNCHANGED <<workerVars, osVars, lc, queue, events, edits, drafts, ready, abandonedIn>>
    /\ UNCHANGED <<extQuit, slowLeft, restartsLeft>>

Window ==
    \/ Click \/ Drag \/ DraftsDue \/ AppQuit \/ QuitStop \/ Receive \/ ExternalQuit
    \/ Handler \/ HandlerStop \/ Joined \/ Deadline \/ GraceExpires \/ WindowHangs

-----------------------------------------------------------------------------
(* The OS and the commands the user sends besides settings *)

\* With the handlers taken, tokio records the signal, two before the worker looks as one; without,
\* its default action ends the process at once.
SignalArrives ==
    /\ Alive
    /\ sig.left > 0
    /\ IF handlers
       THEN sig' = [sig EXCEPT !.left = @ - 1, !.pending = TRUE] /\ UNCHANGED mpc
       ELSE sig' = [sig EXCEPT !.left = @ - 1] /\ mpc' = "exited"
    /\ UNCHANGED <<workerVars, handlers, core, proxy, snapshot, wantProxy, disk, lc, queue, events>>
    /\ UNCHANGED <<edits, drafts, ready, abandonedIn, extQuit, slowLeft, restartsLeft>>

SendSlow ==
    /\ Alive
    /\ mpc = "running" /\ ready /\ slowLeft > 0
    /\ queue' = Append(queue, Slow) /\ slowLeft' = slowLeft - 1
    /\ UNCHANGED <<workerVars, osVars, lc, events, edits, drafts, ready, mpc, abandonedIn>>
    /\ UNCHANGED <<extQuit, restartsLeft>>

SendRestart ==
    /\ Alive
    /\ mpc = "running" /\ ready /\ restartsLeft > 0
    /\ queue' = Append(queue, Restart) /\ restartsLeft' = restartsLeft - 1
    /\ UNCHANGED <<workerVars, osVars, lc, events, edits, drafts, ready, mpc, abandonedIn>>
    /\ UNCHANGED <<extQuit, slowLeft>>

Env == SignalArrives \/ SendSlow \/ SendRestart

-----------------------------------------------------------------------------

Init ==
    /\ wpc = "init" /\ crit = "free" /\ arr = "wait" /\ looping = FALSE /\ cur = 0
    /\ session = FALSE /\ held = FALSE /\ ended = FALSE
    /\ handlers = FALSE /\ sig = [left |-> MaxSignals, pending |-> FALSE, stop |-> "none"]
    /\ core = "none" /\ proxy = FALSE /\ snapshot = FALSE
    /\ wantProxy \in BOOLEAN /\ disk = 0
    /\ lc = "Running" /\ queue = <<>> /\ events = <<>>
    /\ edits = 0 /\ drafts = FALSE /\ ready = FALSE /\ mpc = "running"
    /\ abandonedIn = "none" /\ extQuit = FALSE
    /\ slowLeft = MaxSlow /\ restartsLeft = MaxRestarts

\* Once the process has exited nothing moves; any other state without a step is a deadlock.
Exited == mpc = "exited" /\ UNCHANGED vars

\* A hung window keeps the process; that is not this protocol's to fix. But once a signal asked
\* for a quit, the worker must still stop and end: until it has, nothing moving is a deadlock.
Hung ==
    /\ mpc = "stuck"
    /\ \/ sig.stop = "none" /\ ~sig.pending
       \/ wpc \in {"ended", "gone"}
    /\ UNCHANGED vars

Next == Exited \/ Hung \/ Worker \/ Window \/ Env

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
(* Properties *)

TypeOK ==
    /\ wpc \in {"init", "ended", "gone", "drain", "stopped", "returned"}
              \cup StartPcs \cup TurnPcs \cup IoPcs
    /\ crit \in {"free", "turn", "stop"} /\ arr \in {"wait", "queued", "held"}
    /\ arr = "held" <=> crit = "stop"
    /\ wpc = "idle" => crit # "turn"
    /\ lc \in {"Running", "Stopping", "Abandoned"}
    /\ sig.left \in 0..MaxSignals /\ sig.stop \in {"none", "window", "grace", "second"}
    /\ disk \in 0..MaxEdits /\ edits \in 0..MaxEdits

\* When the process exits, no managed core is left running.
NoOrphanCore == mpc = "exited" => core = "none"

\* A worker that ended on its own stopped the core and restored the system proxy, whether the
\* process then exits or a hung window keeps it.
EndedClean == wpc = "ended" => (core = "none" /\ ~proxy)

\* The desktop never points at the core without the snapshot that puts it back.
SnapshotKept == proxy => snapshot

\* A quit restores the system proxy; it is left to the next start (from its snapshot) only
\* when the worker was abandoned in a step a stop must wait for: a critical one, or the
\* shutdown itself.
ProxyRestored == mpc = "exited" => (~proxy \/ abandonedIn \in {"critical", "shutdown"})

\* The user's last settings change is on disk when the process exits, unless the worker was
\* abandoned, or a second signal told it to stop at once.
SaveWritten == (mpc = "exited" /\ abandonedIn = "none" /\ sig.stop # "second") => disk = edits

\* The same, abandoned or not: fails by design (the abandoned worker writes nothing).
SaveWrittenEvenIfAbandoned == mpc = "exited" => disk = edits

=============================================================================
