module
prelude
public import Init.Data.BitVec.Basic
public import Trusted.MirSemantics

@[expose] public section

/-!
Which snapshots the files in a workspace came from, when it went back to older ones in
between. The functions are `is_on_way` and `end_before` in src/proved/mod.rs, and the loop
that uses them is `came_from` in src/engine/snapshot.rs.
-/

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

/-- For these arguments the function always ends, without a panic, and always returns
this value. -/
def Returns (p : Program) (name : String) (args : List Val) (value : Val) : Prop :=
  ∃ (id : Nat) (body : Body),
    Trusted.MirSemantics.getElem? p.bodies id = some body ∧ body.identity = name ∧
    ¬ Diverges (entryProgForBody p id) { args := args } ∧
    Behavior (entryProgForBody p id) { args := args } (.returned ⟨value, ⟨[]⟩⟩) ∧
    SatisfiesPost (entryProgForBody p id) { args := args }
      (fun out => out = .returned ⟨value, ⟨[]⟩⟩)

/-- An `i64` of Rust. `toInt` is the number that it stands for. -/
abbrev I64 := BitVec 64

def number (n : I64) : Val := .scalar ⟨.i64, true, BitVec.ofNat 128 n.toNat⟩

/-- The workspace went back to the snapshot `to`. The next snapshot after that got the
number `at_`, or a higher one. -/
structure Jump where
  at_ : I64
  to : I64

/-- What the snapshot with this number was made from: the one before it, unless the
workspace went to another one just before. If it did so more than once, the last time
counts. The newest jump is first. -/
def parent : List Jump → Int → Int
  | [], snapshot => snapshot - 1
  | jump :: older, snapshot =>
    if jump.at_.toInt = snapshot then jump.to.toInt else parent older snapshot

/-- One came from the other, over any number of steps. -/
inductive CameFrom (jumps : List Jump) : Int → Int → Prop where
  | itself (snapshot : Int) : CameFrom jumps snapshot snapshot
  | earlier {snapshot old : Int} :
      CameFrom jumps (parent jumps snapshot) old → CameFrom jumps snapshot old

/-- How the program notes jumps: each goes to a snapshot from before it, and none has a
lower number than one that was noted earlier. -/
def InOrder : List Jump → Prop
  | [] => True
  | jump :: older =>
    jump.to.toInt < jump.at_.toInt ∧
    (∀ other, other ∈ older → other.at_.toInt ≤ jump.at_.toInt) ∧
    InOrder older

/-- What the loop answers, which goes over the jumps from the newest to the oldest and
calls the two functions:

    for jump in jumps {
        if is_on_way(snapshot, jump.at, end) { return true; }
        end = end_before(jump.at, jump.to, end);
    }
    is_on_way(snapshot, i64::MIN, end)
-/
def Answers (p : Program) (snapshot : I64) : I64 → List Jump → Bool → Prop
  | end_, [], answer =>
    Returns p "rust-path-v1::is_on_way"
      [number snapshot, number (BitVec.intMin 64), number end_] (.bool answer)
  | end_, jump :: older, answer =>
    ∃ found, Returns p "rust-path-v1::is_on_way"
        [number snapshot, number jump.at_, number end_] (.bool found) ∧
      if found then answer = true
      else ∃ next, Returns p "rust-path-v1::end_before"
          [number jump.at_, number jump.to, number end_] (number next) ∧
        Answers p snapshot next older answer

/-- For any history and any snapshot there is an answer, and it is yes exactly if the
files as they are now came from that snapshot. Now is later than every snapshot. -/
def knows_the_way (p : Program) : Prop :=
  ∀ (jumps : List Jump) (snapshot : I64), InOrder jumps →
    ∃ answer, Answers p snapshot (BitVec.intMax 64) jumps answer ∧
      (answer = true ↔ CameFrom jumps (BitVec.intMax 64).toInt snapshot.toInt)

def specs : Specs := ⟨fun _ _ => True, knows_the_way⟩

end Spec

end
