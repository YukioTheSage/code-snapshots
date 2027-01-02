module
prelude
public import Trusted.MirSemantics

@[expose] public section

/-!
What a merge has to do with a file, going by the version that both sides had last.
The function is `take` in src/proved/mod.rs.
-/
namespace Spec

open Trusted.MirAst Trusted.MirSemantics

/-- For these arguments the function always ends, without a panic, and always returns
this value. -/
def Returns (p : Program) (name : String) (args : List Val) (value : Val) : Prop :=
  ∃ (id : Nat) (body : Body),
    Trusted.MirSemantics.getElem? p.bodies id = some body ∧ body.identity = name ∧
    ¬ DivergesV2 (entryProgForBody p id) { args := args } ∧
    BehaviorV2 (entryProgForBody p id) { args := args } (.returned ⟨value, ⟨[]⟩⟩) ∧
    SatisfiesPostV2 (entryProgForBody p id) { args := args }
      (fun out => out = .returned ⟨value, ⟨[]⟩⟩)

/-- The choices of `Take`, in the order in which Rust has them. -/
inductive Take where
  | ours
  | theirs
  | neither

def Take.number : Take → Nat
  | .ours => 0
  | .theirs => 1
  | .neither => 2

/-- The function chooses this when it is told which of the three are the same. -/
def Takes (p : Program) {File : Type} [DecidableEq File] (base ours theirs : File)
    (choice : Take) : Prop :=
  ∃ type, Returns p "rust-path-v1::take"
    [.bool (decide (ours = base)), .bool (decide (theirs = base)),
      .bool (decide (ours = theirs))]
    (.enumVal type choice.number)

/-- The file after the merge. Nothing if the versions have to be put together. -/
def merged {File : Type} (ours theirs : File) : Take → Option File
  | .ours => some ours
  | .theirs => some theirs
  | .neither => none

/-- For any three versions of any kind of file there is one choice, and

* theirs is only taken if we changed nothing, so none of our work is lost;
* ours is only taken if they changed nothing or did the same, so none of theirs is;
* neither is taken only if both made a change and not the same one;
* the other side, which merges the other way round, gets the same file. -/
def loses_nothing (p : Program) : Prop :=
  ∀ (File : Type) [DecidableEq File] (base ours theirs : File),
    ∃ choice other : Take,
      Takes p base ours theirs choice ∧
      Takes p base theirs ours other ∧
      (choice = .theirs → ours = base) ∧
      (choice = .ours → theirs = base ∨ ours = theirs) ∧
      (choice = .neither → ours ≠ base ∧ theirs ≠ base ∧ ours ≠ theirs) ∧
      merged ours theirs choice = merged theirs ours other

def specs : SpecsV2 := ⟨fun _ _ => True, loses_nothing⟩

end Spec

end
