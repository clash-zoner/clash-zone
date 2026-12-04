--------------------------- MODULE CoreGeneration ---------------------------
(***************************************************************************)
(* Late replies from a replaced core.  Background tasks (delay tests,      *)
(* feeds, unlock checks, exit-IP lookups) report through a CoreReplies     *)
(* stamped with the generation current when they started                   *)
(* (bridge/replies.rs).  The worker advances the generation, under the     *)
(* same lock, when it moves to another core, and tells the window          *)
(* CoreReplaced.  The window applies events in channel order.              *)
(*                                                                         *)
(* This proves properties of the model, not of the Rust code.  Paths are   *)
(* under crates/zone-gui/src unless they name another crate.               *)
(*                                                                         *)
(* `inst` is a ghost: which core process runs.  A task measures through    *)
(* the core it captured; once that core has stopped, what it measures is   *)
(* about no running core ("bogus").                                        *)
(***************************************************************************)
EXTENDS Naturals, Sequences

CONSTANTS
    Fix64a09e3,     \* delay tests and feeds report through CoreReplies (delay.rs:44, 82; feeds.rs:75)
    Fix6c4630e,     \* unlock checks and exit-IP lookups too, and the unlock cache is written only
                    \* while their core is current (handle.rs:308, 316-339, 345-351)
    SendUnderLock,  \* CoreReplies::record checks and sends under one lock (replies.rs:69-77)
    AdvanceFirst,   \* proposed: advance before the old core stops, for a relaunch and for
                    \* RestartCore alike. FALSE is the code now (see Switch)
    Kinds,          \* the kinds of task: "delay" (send) and "unlock" (record, with the cache)
    MaxTasks,
    MaxSwitches

VARIABLES
    gen,       \* CoreGeneration::current (replies.rs:17)
    inst,      \* ghost: the core process that runs
    wpc,       \* the worker: "idle", or between the two halves of a switch
    tasks,     \* the background tasks spawned so far
    chan,      \* the events channel, worker and tasks to window
    seen,      \* the generation the window has heard of: 1 + core_replacements (store.rs:198-204)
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
\* with the current core's client or port (delay.rs:40-47, handle.rs:118, 308, 344).
Spawn(kind) ==
    /\ wpc = "idle" /\ Len(tasks) < MaxTasks
    /\ tasks' = Append(tasks, [kind |-> kind, gen |-> gen, inst |-> inst,
                               pc |-> "measure", valid |-> TRUE])
    /\ UNCHANGED <<gen, inst, wpc, chan, seen, switches, ghosts>>

\* CoreGeneration::advance: the count moves on and CoreReplaced is sent, under the lock
\* (replies.rs:53-58).
Advance ==
    /\ gen' = gen + 1
    /\ chan' = Append(chan, Replaced)

\* A new core in place of the old one: Session::relaunch stops the old core first
\* (zone-core src/session.rs:386-392), as do restart_session (worker.rs:125-127) and
\* RestartCore (handle.rs:299-301, zone-core src/supervisor.rs:183-191).
NewCore == inst' = inst + 1

\* A switch. The code now: a settings change relaunches the core inside save_settings
\* (handle.rs:69) and advances afterwards in after_settings_change (handle.rs:82, 414); a backup
\* restore stops the session, then start_session advances (worker.rs:125-129, 93). RestartCore
\* never advances.
SwitchByRelaunch ==
    /\ wpc = "idle" /\ switches < MaxSwitches
    /\ switches' = switches + 1
    /\ IF AdvanceFirst
       THEN Advance /\ wpc' = "newCorePending" /\ UNCHANGED inst
       ELSE NewCore /\ wpc' = "advancePending" /\ UNCHANGED <<gen, chan>>
    /\ UNCHANGED <<tasks, seen, ghosts>>

SwitchByRestart ==
    /\ wpc = "idle" /\ switches < MaxSwitches
    /\ switches' = switches + 1
    /\ IF AdvanceFirst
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

\* The task talks to the core it captured (delay.rs:76-80, handle.rs:310-312, 346-349).
Measure(t) ==
    /\ tasks[t].pc = "measure"
    /\ tasks' = [tasks EXCEPT ![t].pc = "report", ![t].valid = (tasks[t].inst = inst)]
    /\ UNCHANGED <<gen, inst, wpc, chan, seen, switches, ghosts>>

\* What the task keeps on disk: the unlock cache (handle.rs:316-329).
Cache(t) ==
    /\ staleCached' = (staleCached \/ (tasks[t].kind = "unlock" /\ tasks[t].gen # gen))
    /\ bogusCached' = (bogusCached \/ (tasks[t].kind = "unlock" /\ ~tasks[t].valid))

\* CoreReplies::record: check, record and send under the lock (replies.rs:69-77).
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
(* The window: Store::apply in channel order (store.rs:126-213) *)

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
    \/ SwitchByRelaunch \/ SwitchByRestart \/ SwitchDone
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

\* Nothing measured through a core that had already stopped reaches the store or the cache.
NoReplyFromStoppedCore == ~bogusApplied /\ ~bogusCached

=============================================================================
