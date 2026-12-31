------------------------------ MODULE Overlap -------------------------------
EXTENDS Integers, Sequences, FiniteSets

CONSTANTS
    WorkerCount,   \* threads of the pool that runs the loader's jobs
    BankCount,     \* 1 to 3
    Rounds,        \* how often the game loads its module
    AtlasOverlap,  \* the option `atlas_overlap`
    AnyJobHelps,   \* pessimistic: localization, sound, stats and banks also run other jobs while they wait
    LoopHelps      \* pessimistic: the thread of the loader's state machine runs such jobs as well

\* Three banks stand for all: one that formulas need, a slow one and the tags. With one bank, only the tags are left.
\* "last" has its own kind of job. `banks` sorts them: the first one to load is last.
BankOrder == SubSeq(<<"plain", "slow", "tags">>, 4 - BankCount, 3)
Banks == {BankOrder[i] : i \in 1..BankCount}
BankQueue == SubSeq(<<"bank1", "bank2", "bank3">>, 1, BankCount)
BankJobs == {BankQueue[i] : i \in 1..BankCount}
Step2 == {"content", "templates", "stats"}      \* the jobs, not what they run: see `part`
Parts == <<"stats", "templates", "content">>    \* what the first, second and third job runs
Children == {"templates child", "content child", "atlases child"}
\* Workers are alike, so a busy one has the name of the first job that it took. The state machine has its own thread.
Loop == "loop"
Threads == {"localization", "sound", "last", "after", Loop} \cup Step2 \cup BankJobs \cup Children

VARIABLES
    stack,       \* jobs of each busy thread, the running one first: [job, at, part]
    queue,       \* the pool's jobs; any of them can be next, which includes the game's first in, first out
    unfinished,  \* the game's counter
    step, plan,  \* the game's step, and the jobs it still has to queue in this one
    p,           \* `Progress`
    did,         \* what has finished in this round
    twice,       \* whether something ran more than once in this round
    round
vars == <<stack, queue, unfinished, step, plan, p, did, twice, round>>

Work == {"localization", "voices", "sound", "stats", "templates", "content", "atlases", "last"} \cup Banks
Jobs(q, d) == [queued |-> q, done |-> d]
AllDone(j) == j.done >= j.queued
Init ==
    /\ stack = [t \in Threads |-> <<>>] /\ queue = {} /\ unfinished = 0
    /\ step = 0 /\ plan = <<>> /\ round = 1 /\ did = {} /\ twice = FALSE
    /\ p = [localization |-> Jobs(0, 0), sound |-> Jobs(0, 0), banks |-> Jobs(0, 0), slow |-> Jobs(0, 0),
            tags |-> Jobs(0, 0), other |-> Jobs(0, 0), waiting |-> <<>>, taken |-> 0,
            voices |-> FALSE, atlases |-> FALSE, order |-> 0]

Queue(name) == [p EXCEPT ![name].queued = @ + 1]
FormulaBanksDone == p.banks.done - p.slow.done >= p.banks.queued - p.slow.queued

-----------------------------------------------------------------------------
\* The thread of the state machine. It polls, so a step that may not run is no action here.
LoopFree == stack[Loop] = <<>>

\* `Progress::next` and the hook `step`, then the game's code for that step.
RunStep ==
    /\ LoopFree /\ plan = <<>> /\ UNCHANGED <<stack, queue, unfinished, did, round>>
    /\ \/ /\ p.order = 0 /\ step = 1       \* localization and sound still run: start stats, templates and content
          /\ p' = [p EXCEPT !.order = 1, !.other.queued = @ + 2, !.taken = 0, !.tags.queued = @ + 1]
          /\ plan' = <<"content", "templates", "stats">> /\ step' = 3 /\ UNCHANGED twice
       \/ /\ p.order = 1 /\ step = 3 /\ p.taken >= 3 /\ AllDone(p.sound)
          /\ p' = [p EXCEPT !.order = 2, !.waiting = BankOrder, !.banks.queued = @ + BankCount + 1,
                         !.slow.queued = @ + Cardinality({"slow"} \cap Banks)]
          /\ plan' = Append(BankQueue, "last") /\ step' = 2 /\ UNCHANGED twice
       \/ /\ p.order = 2 /\ step = 2 /\ unfinished = 0
          /\ p' = [p EXCEPT !.order = 0] /\ plan' = <<"after">> /\ step' = 4 /\ UNCHANGED twice
       \/ /\ p.order = 0 /\ step = 0 /\ unfinished = 0
          /\ p' = [p EXCEPT !.localization.queued = @ + 1, !.sound.queued = @ + 1]
          /\ plan' = <<"localization", "sound">> /\ step' = 1 /\ UNCHANGED twice

\* `lock inc [r13+18h]`, then 0x410e9a0
QueueJob ==
    /\ LoopFree /\ plan # <<>>
    /\ queue' = queue \cup {Head(plan)} /\ plan' = Tail(plan) /\ unfinished' = unfinished + 1
    /\ UNCHANGED <<stack, step, p, did, twice, round>>

\* The steps after 3 only wait for all jobs. Then the game can load the module again.
NextRound ==
    /\ step = 4 /\ plan = <<>> /\ unfinished = 0 /\ round < Rounds /\ LoopFree
    /\ round' = round + 1 /\ step' = 0 /\ did' = {} /\ twice' = FALSE
    /\ UNCHANGED <<stack, queue, unfinished, plan, p>>

-----------------------------------------------------------------------------
Idle == [job |-> "", at |-> "", part |-> ""]
Top(t) == IF stack[t] = <<>> THEN Idle ELSE stack[t][1]
At(t, job, at) == Top(t).job = job /\ Top(t).at = at
In(t, part, at) == Top(t).part = part /\ Top(t).at = at
\* The hooks remember the jobs around this one in `INSIDE`.
Inside(t, job, at) == \E i \in DOMAIN stack[t] : stack[t][i].job = job /\ stack[t][i].at = at
InsideOther(t) == \E i \in DOMAIN stack[t] : stack[t][i].part \in {"templates", "content"} /\ i > 1
Go(t, at) == stack' = [stack EXCEPT ![t][1].at = at]
Pop(t) == stack' = [stack EXCEPT ![t] = Tail(@)]
Did(w) == did' = did \cup {w} /\ twice' = (twice \/ w \in did)
Keep == UNCHANGED <<step, plan, round>>
Same == UNCHANGED <<did, twice>>

ChildOf(t) == Top(t).part \o " child"
\* A thread that waits for a smaller job: 0x410ec50 and 0x4108810 run any job of the same priority meanwhile.
Helps(t) ==
    \/ IF t = Loop THEN LoopHelps /\ LoopFree /\ plan = <<>> ELSE FALSE
    \/ Top(t).at = "child" /\ ChildOf(t) \notin did
    \/ AnyJobHelps /\ Top(t).at \in {"run", "text", "load"}
First(job) == CASE job \in Step2 -> "take" [] job \in BankJobs -> "pop" [] OTHER -> "run"
\* Bank jobs are alike, and so are the jobs for templates and stats: take them in one order.
Twins == {job \in queue : \E twin \in queue :
    <<twin, job>> \in {<<"bank1", "bank2">>, <<"bank1", "bank3">>, <<"bank2", "bank3">>, <<"templates", "stats">>}}
Busy == Cardinality({t \in Threads \ {Loop} : stack[t] # <<>>})
Take(t) ==
    /\ \E job \in queue \ Twins :
         /\ Helps(t) \/ (t = job /\ stack[t] = <<>> /\ Busy < WorkerCount)
         /\ queue' = queue \ {job}
         /\ stack' = [stack EXCEPT ![t] = <<[job |-> job, at |-> First(job), part |-> ""]>> \o @]
    /\ UNCHANGED <<unfinished, p>> /\ Same /\ Keep

\* `localization`: the text, then early what a later job does with the voices.
Localization(t) ==
    \/ /\ At(t, "localization", "run") /\ Go(t, "voices") /\ Did("localization")
       /\ p' = [p EXCEPT !.localization.done = @ + 1] /\ UNCHANGED unfinished
    \/ /\ At(t, "localization", "voices") /\ Go(t, "finish") /\ Did("voices")
       /\ p' = [p EXCEPT !.voices = TRUE] /\ UNCHANGED unfinished
\* `sound` up to and including `sound_end`
Sound(t) ==
    /\ At(t, "sound", "run") /\ Go(t, "finish") /\ Did("sound")
    /\ p' = [p EXCEPT !.sound.done = p.sound.queued] /\ UNCHANGED unfinished
\* `bank` and `load_bank`
Bank(t) ==
    \/ /\ Top(t).job \in BankJobs /\ Top(t).at = "pop" /\ p.waiting # <<>>
       /\ stack' = [stack EXCEPT ![t][1].at = "load", ![t][1].part = p.waiting[Len(p.waiting)]]
       /\ p' = [p EXCEPT !.waiting = SubSeq(@, 1, Len(@) - 1)] /\ UNCHANGED unfinished /\ Same
    \/ /\ Top(t).at = "load" /\ Go(t, "finish") /\ Did(Top(t).part)
       /\ p' = [p EXCEPT !.banks.done = @ + 1,
                         !.slow.done = @ + (IF Top(t).part = "slow" THEN 1 ELSE 0),
                         !.tags.done = IF Top(t).part = "tags" THEN p.tags.queued ELSE @]
       /\ UNCHANGED unfinished
\* `last_bank`
LastBank(t) ==
    /\ At(t, "last", "run") /\ Go(t, "finish") /\ Did("last")
    /\ p' = [p EXCEPT !.banks.done = @ + 1] /\ UNCHANGED unfinished
\* The jobs of step 3 and later use up what ran early: `voices`, `atlases`.
After(t) ==
    /\ At(t, "after", "run") /\ Go(t, "finish") /\ Same
    /\ p' = [p EXCEPT !.voices = FALSE, !.atlases = FALSE] /\ UNCHANGED unfinished

\* `step_2`. The job for content is counted by its caller, the functions for stats and templates count themselves.
Counted(t) == Top(t).job = "content"
TakePart(t) ==
    /\ Top(t).at = "take"
    /\ LET part == Parts[p.taken + 1] IN
       /\ stack' = [stack EXCEPT ![t][1].part = part,
                     ![t][1].at = CASE part = "stats" -> "text" [] part = "templates" -> "tags" [] OTHER -> "child"]
       /\ unfinished' = unfinished + (IF Counted(t) /\ part # "content" THEN 1 ELSE 0)
       /\ queue' = IF part = "content" THEN queue \cup {"content child"} ELSE queue
    /\ p' = [p EXCEPT !.taken = @ + 1,
                      !.sound.done = IF Inside(t, "sound", "run") THEN p.sound.queued ELSE @]
    /\ Same /\ Keep

\* `formulas` and `stats_end`
Stats(t) ==
    \/ In(t, "stats", "text") /\ Go(t, "formulas wait") /\ UNCHANGED <<p, unfinished>> /\ Same
    \/ /\ In(t, "stats", "formulas wait") /\ p.order # 1 /\ FormulaBanksDone
       /\ Inside(t, "localization", "run") \/ AllDone(p.localization)
       /\ Go(t, "formulas") /\ UNCHANGED <<p, unfinished>> /\ Same
    \/ /\ In(t, "stats", "formulas") /\ AllDone(p.banks)
       /\ Go(t, "scripts") /\ UNCHANGED <<p, unfinished>> /\ Same
    \/ /\ In(t, "stats", "scripts") /\ (InsideOther(t) \/ AllDone(p.other))
       /\ Go(t, "end") /\ UNCHANGED <<p, unfinished>> /\ Same
    \/ /\ In(t, "stats", "end") /\ Go(t, IF Counted(t) THEN "finish" ELSE "return") /\ Did("stats")
       /\ unfinished' = unfinished - 1 /\ UNCHANGED p

CountOther(set) == [set EXCEPT !.other.done = @ + 1]
Templates(t) ==
    \/ /\ In(t, "templates", "tags") /\ AllDone(p.tags) /\ Go(t, "child")
       /\ queue' = queue \cup {"templates child"} /\ UNCHANGED <<p, unfinished>> /\ Same
    \/ /\ In(t, "templates", "child") /\ "templates child" \in did /\ Go(t, "count") /\ Did("templates")
       /\ unfinished' = unfinished - 1 /\ UNCHANGED <<p, queue>>
    \/ /\ In(t, "templates", "count") /\ Go(t, IF Counted(t) THEN "finish" ELSE "return")
       /\ p' = CountOther(p) /\ UNCHANGED <<unfinished, queue>> /\ Same

Content(t) ==
    \/ /\ In(t, "content", "child") /\ "content child" \in did /\ Did("content")
       /\ stack' = [stack EXCEPT ![t][1].part = "atlases", ![t][1].at = "child"]
       /\ queue' = queue \cup {"atlases child"}
       /\ p' = IF AtlasOverlap THEN CountOther(p) ELSE p
    \/ /\ In(t, "atlases", "child") /\ "atlases child" \in did /\ Did("atlases") /\ Go(t, "finish")
       /\ p' = [IF AtlasOverlap THEN p ELSE CountOther(p) EXCEPT !.atlases = TRUE]
       /\ UNCHANGED queue

\* A smaller job of the game: it waits for nothing.
Child(t) ==
    /\ Top(t).job \in Children
    /\ Pop(t) /\ did' = did \cup {Top(t).job} /\ UNCHANGED <<p, unfinished, queue, twice>>
\* `lock dec [+18h]`, the last thing that a job does
Finish(t) ==
    /\ Top(t).at = "finish"
    /\ Pop(t) /\ unfinished' = unfinished - 1 /\ UNCHANGED <<p, queue>> /\ Same
Return(t) ==
    /\ Top(t).at = "return" /\ Pop(t) /\ UNCHANGED <<p, queue, unfinished>> /\ Same

Run(t) ==
    \/ Take(t) \/ TakePart(t)
    \/ /\ Keep /\ (Templates(t) \/ Child(t) \/ Finish(t) \/ Return(t) \/ (Content(t) /\ UNCHANGED unfinished))
    \/ /\ Keep /\ UNCHANGED queue
       /\ (Localization(t) \/ Sound(t) \/ Bank(t) \/ LastBank(t) \/ After(t) \/ Stats(t))

Done == round = Rounds /\ step = 4 /\ plan = <<>> /\ unfinished = 0 /\ queue = {} /\ \A t \in Threads : stack[t] = <<>>
\* To check fewer states, steps go first whose order cannot matter: they allow more to others, never less, and no
\* property looks at them. What a job does when it starts belongs to taking it.
Early == {t \in Threads : Top(t).at \in {"take", "pop", "finish", "return", "count"}}
Next ==
    IF plan # <<>> /\ LoopFree THEN QueueJob
    ELSE IF Early # {} THEN \E t \in Early : Run(t)
    ELSE RunStep \/ NextRound \/ (\E t \in Threads : Run(t)) \/ (Done /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars /\ WF_vars(Next)

-----------------------------------------------------------------------------
\* What must have finished before something else starts.
Needs(t, part, at, set) == In(t, part, at) => set \subseteq did
Dependencies == \A t \in Threads :
    /\ Needs(t, "templates", "child", {"tags"})
    /\ Needs(t, "stats", "formulas", (Banks \ {"slow"}) \cup {"last"})
    /\ Needs(t, "stats", "formulas", {"localization"}) \/ Inside(t, "localization", "run")
    /\ Needs(t, "stats", "scripts", Banks \cup {"last"})
    /\ Needs(t, "stats", "end", {"content", "templates"}) \/ InsideOther(t)
SoundFirst == p.order = 2 => "sound" \in did \/ \E t \in Threads : Inside(t, "sound", "run")
\* Step 3 and later see all work done, each part of it once.
AllBeforeStep3 == (step = 4 => Work \subseteq did) /\ ~twice
\* The cases that the hooks only write to the log: a part runs inside a job that it may have to wait for.
NeverInside == \A t \in Threads : \A i, below \in DOMAIN stack[t] : i < below /\ stack[t][i].part # "" =>
    /\ stack[t][i].job \in Step2 => stack[t][below].job \notin {"localization", "sound"}
    /\ stack[t][i].part = "stats" => stack[t][below].part \notin {"templates", "content"}
Counter == unfinished >= 0
Finishes == <>Done
=============================================================================
