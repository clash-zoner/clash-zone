-------------------------------- MODULE Saves --------------------------------
(***************************************************************************)
(* The settings save protocol between the window and the worker.  The     *)
(* window sends whole settings in Command::SaveSettings; the worker        *)
(* answers each with Event::Settings (what is in effect) and then          *)
(* Event::SaveAnswered (handle.rs:56-90).  The worker also sends Settings  *)
(* that no save caused: when it starts, when the user changes a setting    *)
(* elsewhere (the mode, the system proxy, TUN, from the tray, a hotkey or  *)
(* the Home page), and when it republishes.                                *)
(*                                                                         *)
(* This proves properties of the model, not of the Rust code.  Paths are   *)
(* under crates/zone-gui/src unless they name another crate.               *)
(*                                                                         *)
(* Settings are three switches: "a" and "b", which the settings page       *)
(* toggles, and "x", which only changes outside it.                        *)
(***************************************************************************)
EXTENDS Naturals, Sequences

CONSTANTS
    Fix7ae2634,  \* changes build on the last save sent until all are answered
                 \* (store.rs:222-239, app/save.rs:63-66), and every save is answered (handle.rs:88)
    Fix0106cb9,  \* the page shows the settings changes build on (pages/settings.rs:103)
    Answer,      \* "Once" (handle.rs:88); mutations: "Skip" (a refused save is not answered),
                 \* "Twice" (an accepted save is answered twice)
    MergeSaves,  \* the worker applies only the switches a save changed from the settings it
                 \* was built on (handle.rs:75, bridge/change.rs:28); before e0c6a2d, the
                 \* whole save
    Refusals,    \* the worker may refuse a save and put the settings back
                 \* (zone-core src/session.rs:349-355, 398-399)
    MaxToggles, MaxOther, MaxRepublish

ASSUME Answer \in {"Once", "Skip", "Twice"}

Fields == {"a", "b"}
Default == [f \in {"a", "b", "x"} |-> FALSE]

VARIABLES
    worker,      \* Session::settings, in effect
    queue,       \* commands channel: saves, with the settings each was built on
    events,      \* events channel, worker to window
    startup,     \* Store::startup (store.rs:29-34): "Starting" or "Ready"
    store,       \* Store::settings, as last reported (store.rs:76)
    unanswered,  \* Store::unanswered: how many saves (0 for None) ...
    last,        \* ... and the settings of the last (store.rs:52-58)
    intent,      \* ghost: what the user last asked for each of "a" and "b"
    refused,     \* ghost: the worker refused a save since the window last had all answered
    lost,        \* ghost: a change of the user's was dropped though no refusal explains it
    xWanted,     \* ghost: what the last change outside the settings page set "x" to
    xLost,       \* ghost: a save put "x" back
    started, toggles, others, republished

vars == <<worker, queue, events, startup, store, unanswered, last, intent, refused, lost,
          xWanted, xLost, started, toggles, others, republished>>
counters == <<started, toggles, others, republished>>

\* Store::settings_to_change (store.rs:235-239); before 7ae2634, the settings in effect.
ToChange == IF Fix7ae2634 /\ unanswered > 0 THEN last ELSE store
\* What the page shows (pages/settings.rs:103); before 0106cb9, the settings in effect.
Shown == IF Fix0106cb9 THEN ToChange ELSE store

Same(s, t) == \A f \in Fields : s[f] = t[f]

SettingsEvent(s) == [t |-> "settings", s |-> s]
Answered == [t |-> "answered", s |-> Default]

-----------------------------------------------------------------------------
(* The window *)

\* The user flips a switch as the page shows it; AppView::save builds the change on
\* settings_to_change and sends it unless it changes nothing (app/save.rs:60-79). Before the
\* worker reported the settings the change is dropped by design (app/save.rs:56-59, 69-70).
Toggle(f) ==
    /\ toggles < MaxToggles
    /\ toggles' = toggles + 1
    /\ LET want == ~Shown[f]
           base == ToChange
           next == [base EXCEPT ![f] = want]
       IN CASE startup = "Starting" ->
                 UNCHANGED <<queue, unanswered, last, intent, lost>>
            [] startup = "Ready" /\ next = base ->
                 /\ intent' = [intent EXCEPT ![f] = want]
                 /\ UNCHANGED <<queue, unanswered, last, lost>>
            [] startup = "Ready" /\ next # base ->
                 /\ intent' = [intent EXCEPT ![f] = want]
                 /\ queue' = Append(queue, [next |-> next, base |-> base])
                 /\ IF Fix7ae2634
                    THEN unanswered' = unanswered + 1 /\ last' = next
                    ELSE UNCHANGED <<unanswered, last>>
                 /\ lost' = (lost \/ ~Same(next, intent'))
    /\ UNCHANGED <<worker, events, startup, store, refused, xWanted, xLost, started, others>>
    /\ UNCHANGED republished

\* Store::apply (store.rs:126-147). Once every save is answered, changes build on the settings
\* in effect again: those hold the user's changes, unless the worker refused one.
Receive ==
    /\ events # <<>>
    /\ events' = Tail(events)
    /\ LET e == Head(events) IN
       CASE e.t = "core" ->
              /\ startup' = "Ready"
              /\ UNCHANGED <<store, unanswered, intent, refused, lost>>
         [] e.t = "settings" ->
              /\ store' = e.s
              /\ UNCHANGED <<startup, unanswered, intent, refused, lost>>
         [] e.t = "answered" /\ ~Fix7ae2634 ->
              UNCHANGED <<startup, store, unanswered, intent, refused, lost>>
         [] e.t = "answered" /\ Fix7ae2634 /\ unanswered > 1 ->
              /\ unanswered' = unanswered - 1
              /\ UNCHANGED <<startup, store, intent, refused, lost>>
         [] e.t = "answered" /\ Fix7ae2634 /\ unanswered <= 1 ->
              /\ unanswered' = 0
              /\ IF refused
                 THEN intent' = [f \in Fields |-> store[f]] /\ refused' = FALSE
                      /\ UNCHANGED lost
                 ELSE lost' = (lost \/ ~Same(store, intent)) /\ UNCHANGED <<intent, refused>>
              /\ UNCHANGED <<startup, store>>
    /\ UNCHANGED <<worker, queue, last, xWanted, xLost, counters>>

-----------------------------------------------------------------------------
(* The worker *)

\* start_session publishes the core state, then the settings (worker.rs:104, 149-150).
Start ==
    /\ ~started
    /\ started' = TRUE
    /\ events' = events \o <<[t |-> "core", s |-> Default], SettingsEvent(worker)>>
    /\ UNCHANGED <<worker, queue, startup, store, unanswered, last, intent, refused, lost>>
    /\ UNCHANGED <<xWanted, xLost, toggles, others, republished>>

Answers(n) == [i \in 1..n |-> Answered]

\* Command::SaveSettings (handle.rs:56-90): Session::save_settings takes the settings
\* (zone-core src/session.rs:330-370) or puts the old ones back, then the worker sends the
\* settings in effect and SaveAnswered.
HandleSave ==
    /\ started /\ queue # <<>>
    /\ queue' = Tail(queue)
    /\ LET save == Head(queue)
           taken == IF MergeSaves
                    THEN [f \in {"a", "b", "x"} |->
                            IF save.next[f] # save.base[f] THEN save.next[f] ELSE worker[f]]
                    ELSE save.next
       IN \/ /\ worker' = taken
             /\ events' = events \o <<SettingsEvent(taken)>>
                                 \o Answers(IF Answer = "Twice" THEN 2 ELSE 1)
             /\ xLost' = (xLost \/ taken.x # xWanted)
             /\ UNCHANGED refused
          \/ /\ Refusals
             /\ refused' = TRUE
             /\ events' = events \o <<SettingsEvent(worker)>>
                                 \o Answers(IF Answer = "Skip" THEN 0 ELSE 1)
             /\ UNCHANGED <<worker, xLost>>
    /\ UNCHANGED <<startup, store, unanswered, last, intent, lost, xWanted, counters>>

\* A setting changed outside the settings page, and saved by the session: SetMode
\* (handle.rs:121-127, zone-core src/session.rs:298-314), SetSystemProxy (handle.rs:244-251,
\* src/session.rs:317-321), SetTun (handle.rs:252-261), from the tray, a hotkey
\* (worker.rs:227-237) or the Home page.
OtherChange ==
    /\ started /\ others < MaxOther
    /\ others' = others + 1
    /\ worker' = [worker EXCEPT !.x = ~worker.x]
    /\ xWanted' = ~worker.x
    /\ events' = Append(events, SettingsEvent(worker'))
    /\ UNCHANGED <<queue, startup, store, unanswered, last, intent, refused, lost, xLost>>
    /\ UNCHANGED <<started, toggles, republished>>

\* Settings sent again with nothing changed: publish_session after the core's events lagged
\* (worker.rs:355).
Republish ==
    /\ started /\ republished < MaxRepublish
    /\ republished' = republished + 1
    /\ events' = Append(events, SettingsEvent(worker))
    /\ UNCHANGED <<worker, queue, startup, store, unanswered, last, intent, refused, lost>>
    /\ UNCHANGED <<xWanted, xLost, started, toggles, others>>

-----------------------------------------------------------------------------

Init ==
    /\ worker = Default /\ queue = <<>> /\ events = <<>> /\ startup = "Starting"
    /\ store = Default /\ unanswered = 0 /\ last = Default
    /\ intent = [f \in Fields |-> FALSE] /\ refused = FALSE /\ lost = FALSE
    /\ xWanted = FALSE /\ xLost = FALSE
    /\ started = FALSE /\ toggles = 0 /\ others = 0 /\ republished = 0

Quiescent == queue = <<>> /\ events = <<>>

\* Nothing left to send, handle or apply.
Done ==
    /\ Quiescent /\ started /\ toggles = MaxToggles /\ others = MaxOther
    /\ republished = MaxRepublish
    /\ UNCHANGED vars

Next ==
    \/ \E f \in Fields : Toggle(f)
    \/ Receive \/ Start \/ HandleSave \/ OtherChange \/ Republish
    \/ Done

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
(* Properties *)

InFlight == Len(queue) + Len(SelectSeq(events, LAMBDA e: e.t = "answered"))

TypeOK ==
    /\ unanswered \in 0..MaxToggles
    /\ startup \in {"Starting", "Ready"}

\* No lost update: every save the window sends, and the settings in effect once all are
\* answered, hold every change the user made, unless the worker refused it.
NoLostUpdate == ~lost

\* While saves are unanswered, the page shows what the user asked for.
ShownIsIntent == (startup = "Ready" /\ unanswered > 0) => Same(Shown, intent)

\* Once all saves are answered and applied, the window builds on and shows the worker's
\* settings: it is never stuck on a stale copy.
NotStuck == Quiescent => (unanswered = 0 /\ ToChange = worker)

\* The count of unanswered saves is the number of saves in flight: it never drifts.
CountMatches == Fix7ae2634 => unanswered = InFlight

\* A setting changed outside the settings page is not put back by a save.
NonSaveChangeKept == ~xLost

=============================================================================
