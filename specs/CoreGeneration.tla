--------------------------- MODULE CoreGeneration ---------------------------
(***************************************************************************)
(* Late replies from a replaced core.  Background tasks (delay tests,      *)
(* feeds, unlock checks, exit-IP lookups) report through a CoreReplies     *)
(* stamped with the generation current when they started                   *)
(* (bridge/replies.rs).  The worker advances the generation, under the     *)
(* same lock, when it leaves a core, and tells the window CoreReplaced.    *)
(* The window applies events in channel order.                             *)
(*                                                                         *)
(* This proves properties of the model, not of the Rust code.  Paths are   *)
(* under crates/zone-gui/src unless they name another crate.               *)
(*                                                                         *)
(* `inst` is a ghost: the core the session uses, with the config it runs.  *)
(* A task measures through the core it captured; once the worker has left  *)
(* that core (stopped it, moved the session to another, or handed it       *)
(* another config, where a node of the same name can be another node),     *)
(* what it measures is not about the session's core ("bogus").             *)
(***************************************************************************)
EXTENDS Naturals, Sequences

CONSTANTS
    Fix64a09e3,     \* delay tests and feeds report through CoreReplies (delay.rs:44, 82; feeds.rs:75)
    Fix6c4630e,     \* unlock checks and exit-IP lookups too, and the unlock cache is written only
                    \* while their core is current (handle.rs:323, 331-354, 359-365)
    SendUnderLock,  \* CoreReplies::record checks and sends under one lock (replies.rs:72-80)
    AdvanceFirst,   \* the generation advances before the worker leaves a core: before a settings
                    \* change to the core (handle.rs:65-70, 260-264), before restart_session
                    \* stops the session (worker.rs:126-131) and before RestartCore
                    \* (handle.rs:311-313). FALSE is the code before 81438ba (see SwitchByRelaunch)
    AdvanceOnProfile, \* the generation advances before the core is handed another config: a
                    \* profile activated, removed, updated or reloaded, or updated on schedule
                    \* (see SwitchByProfile). FALSE is the code before it did
    Kinds,          \* the kinds of task: "delay" (send) and "unlock" (record, with the cache)
    MaxTasks,
    MaxSwitches

VARIABLES
    gen,       \* CoreGeneration::current (replies.rs:17)
    inst,      \* ghost: the core the session uses
    wpc,       \* the worker: "idle", or between the two halves of a switch
    tasks,     \* the background tasks spawned so far
    chan,      \* the events channel, worker and tasks to window
    seen,      \* the generation the window has heard of: 1 + core_replacements (store.rs:203-209)
    switches,
    staleApplied, staleCached, bogusApplied, bogusCached   \* ghosts for the invariants

vars == <<gen, inst, wpc, tasks, chan, seen, switches,
          staleApplied, staleCached, bogusApplied, bogusCached>>
ghosts == <<staleApplied, staleCached, bogusApplied, bogusCached>>

Guarded(kind) == CASE kind = "delay" -> Fix64a09e3
                   [] kind = "unlock" -> Fix6c4630e

Reply(t) == [t |-> "reply", gen |-> tasks[t].gen, valid |-> tasks[t].valid]
Replaced == [t |-> "replaced", gen |-> 0, valid |-> TRUE]

-----------------------------------------------------------------------------
(* The worker *)

\* CoreGeneration::replies captures the generation (replies.rs:43-49) for a task the worker spawns
\* with the current core's client or port (delay.rs:40-47, handle.rs:123, 323, 359).
Spawn(kind) ==
    /\ wpc = "idle" /\ Len(tasks) < MaxTasks
    /\ tasks' = Append(tasks, [kind |-> kind, gen |-> gen, inst |-> inst,
                               pc |-> "measure", valid |-> TRUE])
    /\ UNCHANGED <<gen, inst, wpc, chan, seen, switches, ghosts>>

\* CoreGeneration::advance: the count moves on and CoreReplaced is sent, under the lock
\* (replies.rs:56-61).
Advance ==
    /\ gen' = gen + 1
    /\ chan' = Append(chan, Replaced)

\* The session leaves its core for another: Session::relaunch stops the old core or attaches
\* elsewhere (zone-core src/session.rs:386-392), restart_session stops the session
\* (worker.rs:129-131), RestartCore restarts the core (handle.rs:313,
\* zone-core src/supervisor.rs:183-191).
NewCore == inst' = inst + 1

\* A switch. With AdvanceFirst, the code now: advance, then the new core. Before 81438ba: a
\* settings change relaunched the core inside save_settings and advanced afterwards in
\* after_settings_change, and a backup restore stopped the session, then start_session advanced.
SwitchByRelaunch ==
    /\ wpc = "idle" /\ switches < MaxSwitches
    /\ switches' = switches + 1
    /\ IF AdvanceFirst
       THEN Advance /\ wpc' = "newCorePending" /\ UNCHANGED inst
       ELSE NewCore /\ wpc' = "advancePending" /\ UNCHANGED <<gen, chan>>
    /\ UNCHANGED <<tasks, seen, ghosts>>

\* RestartCore. Before 81438ba it never advanced.
SwitchByRestart ==
    /\ wpc = "idle" /\ switches < MaxSwitches
    /\ switches' = switches + 1
    /\ IF AdvanceFirst
       THEN Advance /\ wpc' = "newCorePending" /\ UNCHANGED inst
       ELSE NewCore /\ UNCHANGED <<gen, chan, wpc>>
    /\ UNCHANGED <<tasks, seen, ghosts>>

\* A profile change: the core is handed another config. With AdvanceOnProfile, the code now:
\* advance before ActivateProfile and ReloadConfig (handle.rs:175-176, 286-287), before
\* UpdateProfile, UpdateAllProfiles and RemoveProfile when they touch the running profile
\* (handle.rs:196-200, 210-223, 233-237), and before a scheduled update of it
\* (core_events.rs:19-28); then the session hands the core the config
\* (zone-core src/session.rs:237, 287, 311). The feeds start again afterwards on the new generation
\* (handle.rs:399-405). Before, it never advanced.
SwitchByProfile ==
    /\ wpc = "idle" /\ switches < MaxSwitches
    /\ switches' = switches + 1
    /\ IF AdvanceOnProfile
       THEN Advance /\ wpc' = "newCorePending" /\ UNCHANGED inst
       ELSE NewCore /\ UNCHANGED <<gen, chan, wpc>>
    /\ UNCHANGED <<tasks, seen, ghosts>>

SwitchDone ==
    \/ /\ wpc = "advancePending"
       /\ Advance /\ wpc' = "idle"
       /\ UNCHANGED <<inst, tasks, seen, switches, ghosts>>
    \/ /\ wpc = "newCorePending"
       /\ NewCore /\ wpc' = "idle"
       /\ UNCHANGED <<gen, chan, tasks, seen, switches, ghosts>>

-----------------------------------------------------------------------------
(* The tasks *)

\* The task talks to the core it captured (delay.rs:76-80, handle.rs:325-328, 361-364).
Measure(t) ==
    /\ tasks[t].pc = "measure"
    /\ tasks' = [tasks EXCEPT ![t].pc = "report", ![t].valid = (tasks[t].inst = inst)]
    /\ UNCHANGED <<gen, inst, wpc, chan, seen, switches, ghosts>>

\* What the task keeps on disk: the unlock cache (handle.rs:331-344).
Cache(t) ==
    /\ staleCached' = (staleCached \/ (tasks[t].kind = "unlock" /\ tasks[t].gen # gen))
    /\ bogusCached' = (bogusCached \/ (tasks[t].kind = "unlock" /\ ~tasks[t].valid))

\* CoreReplies::record: check, record and send under the lock (replies.rs:72-80).
ReportUnderLock(t) ==
    /\ tasks[t].pc = "report" /\ Guarded(tasks[t].kind) /\ SendUnderLock
    /\ tasks' = [tasks EXCEPT ![t].pc = "done"]
    /\ IF tasks[t].gen = gen
       THEN chan' = Append(chan, Reply(t)) /\ Cache(t)
       ELSE UNCHANGED <<chan, staleCached, bogusCached>>
    /\ UNCHANGED <<gen, inst, wpc, seen, switches, staleApplied, bogusApplied>>

\* A mutation: the check under the lock, the record and the send after it.
Check(t) ==
    /\ tasks[t].pc = "report" /\ Guarded(tasks[t].kind) /\ ~SendUnderLock
    /\ tasks' = [tasks EXCEPT ![t].pc = IF tasks[t].gen = gen THEN "send" ELSE "done"]
    /\ UNCHANGED <<gen, inst, wpc, chan, seen, switches, ghosts>>

SendChecked(t) ==
    /\ tasks[t].pc = "send"
    /\ tasks' = [tasks EXCEPT ![t].pc = "done"]
    /\ chan' = Append(chan, Reply(t)) /\ Cache(t)
    /\ UNCHANGED <<gen, inst, wpc, seen, switches, staleApplied, bogusApplied>>

\* Before the fix: straight onto the worker's event channel, the cache written regardless
\* (UnlockRunner::refresh).
ReportRaw(t) ==
    /\ tasks[t].pc = "report" /\ ~Guarded(tasks[t].kind)
    /\ tasks' = [tasks EXCEPT ![t].pc = "done"]
    /\ chan' = Append(chan, Reply(t)) /\ Cache(t)
    /\ UNCHANGED <<gen, inst, wpc, seen, switches, staleApplied, bogusApplied>>

-----------------------------------------------------------------------------
(* The window: Store::apply in channel order (store.rs:126-218) *)

Apply ==
    /\ chan # <<>>
    /\ chan' = Tail(chan)
    /\ CASE Head(chan).t = "replaced" ->
              /\ seen' = seen + 1
              /\ UNCHANGED <<staleApplied, bogusApplied>>
         [] Head(chan).t = "reply" ->
              /\ staleApplied' = (staleApplied \/ Head(chan).gen < seen)
              /\ bogusApplied' = (bogusApplied \/ ~Head(chan).valid)
              /\ UNCHANGED seen
    /\ UNCHANGED <<gen, inst, wpc, tasks, switches, staleCached, bogusCached>>

-----------------------------------------------------------------------------

\* The session has started: generation 1, and the window has heard of it.
Init ==
    /\ gen = 1 /\ inst = 1 /\ wpc = "idle" /\ tasks = <<>> /\ chan = <<>> /\ seen = 1
    /\ switches = 0
    /\ staleApplied = FALSE /\ staleCached = FALSE /\ bogusApplied = FALSE /\ bogusCached = FALSE

Quiet ==
    /\ chan = <<>> /\ wpc = "idle"
    /\ \A t \in DOMAIN tasks : tasks[t].pc = "done"
    /\ UNCHANGED vars

Next ==
    \/ \E kind \in Kinds : Spawn(kind)
    \/ SwitchByRelaunch \/ SwitchByRestart \/ SwitchByProfile \/ SwitchDone
    \/ \E t \in DOMAIN tasks : Measure(t)
    \/ \E t \in DOMAIN tasks : ReportUnderLock(t)
    \/ \E t \in DOMAIN tasks : Check(t)
    \/ \E t \in DOMAIN tasks : SendChecked(t)
    \/ \E t \in DOMAIN tasks : ReportRaw(t)
    \/ Apply
    \/ Quiet

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
(* Properties *)

TypeOK ==
    /\ seen <= gen
    /\ \A t \in DOMAIN tasks : tasks[t].gen <= gen

\* Once the window has heard CoreReplaced for g + 1, no reply from generation g reaches the store.
NoReplyAfterReplaced == ~staleApplied

\* A task writes the unlock cache only while its core is the current one.
CacheOnlyCurrent == ~staleCached

\* Nothing measured through a core the worker has left (stopped, moved the session away from, or
\* handed another config) reaches the store or the cache.
NoReplyFromStoppedCore == ~bogusApplied /\ ~bogusCached

=============================================================================
