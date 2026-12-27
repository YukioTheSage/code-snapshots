module
prelude
public import Trusted.MirSemantics

@[expose] public section

/-!
Which paths can be used inside a workspace. A path comes from a store, another computer
or somebody else's repository, and what is written there must stay in the workspace and
out of the folder of git. The functions are `byte`, `read` and `can_end` in
src/proved/mod.rs, and the loop that uses them is `is_safe` in src/path.rs.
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

/-- The names between the slashes, as bytes. "a/b" has two, "/a" has an empty one. -/
def names : List Nat → List (List Nat)
  | [] => [[]]
  | byte :: rest =>
    if byte = 47 then [] :: names rest
    else match names rest with
      | [] => [[byte]]
      | first :: others => (byte :: first) :: others

/-- Only dots and spaces, which Windows drops at the end of a name. -/
def OnlyEnds (name : List Nat) : Prop :=
  ∀ byte, byte ∈ name → byte = 46 ∨ byte = 32

def lower (byte : Nat) : Nat :=
  if 65 ≤ byte ∧ byte ≤ 90 then byte + 32 else byte

/-- ".git" in small or large letters. On Windows also "git~1", its short name, and both
with dots and spaces after them. -/
def IsGit (windows : Bool) (name : List Nat) : Prop :=
  ∃ start ends, name = start ++ ends ∧
    ((ends = [] ∧ start.map lower = [46, 103, 105, 116]) ∨
     (windows = true ∧ OnlyEnds ends ∧
       (start.map lower = [46, 103, 105, 116] ∨
        start.map lower = [103, 105, 116, 126, 49])))

structure Usable (windows : Bool) (name : List Nat) : Prop where
  not_empty : name ≠ []
  not_here : name ≠ [46]
  not_above : name ≠ [46, 46]
  no_zero : ¬ 0 ∈ name
  not_git : ¬ IsGit windows name
  /-- "\" is a slash there, and ":" begins a drive or a hidden part of a file. -/
  on_windows : windows = true → ¬ 92 ∈ name ∧ ¬ 58 ∈ name ∧ ¬ OnlyEnds name

/-- What the loop answers, which calls the functions for one byte after the other:

    for each in path { name = read(name, byte(each, windows), windows); }
    can_end(name)
-/
def Answers (p : Program) (windows : Bool) : Val → List Nat → Bool → Prop
  | name, [], answer => Returns p "rust-path-v1::can_end" [name] (.bool answer)
  | name, each :: rest, answer =>
    ∃ byte next,
      Returns p "rust-path-v1::byte"
        [.scalar ⟨.i8, false, BitVec.ofNat 128 each⟩, .bool windows] byte ∧
      Returns p "rust-path-v1::read" [name, byte, .bool windows] next ∧
      Answers p windows next rest answer

/-- `Name::Start`, the first choice of the type that `read` takes. -/
def IsStart (p : Program) (value : Val) : Prop :=
  ∃ id body type,
    Trusted.MirSemantics.getElem? p.bodies id = some body ∧
    body.identity = "rust-path-v1::read" ∧
    Trusted.MirSemantics.getElem? body.locals 1 = some (.enum type) ∧
    value = .enumVal type 0

/-- For every path of any length there is an answer, and it is yes exactly if all names in
it can be used. -/
def refuses_what_leaves (p : Program) : Prop :=
  (∃ start, IsStart p start) ∧
  ∀ (windows : Bool) (path : List Nat) (start : Val),
    (∀ byte, byte ∈ path → byte < 256) → IsStart p start →
    ∃ answer, Answers p windows start path answer ∧
      (answer = true ↔ ∀ name, name ∈ names path → Usable windows name)

def specs : SpecsV2 := ⟨fun _ _ => True, refuses_what_leaves⟩

end Spec

end
