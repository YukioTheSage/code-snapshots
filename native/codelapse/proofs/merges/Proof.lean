module
prelude
public import Expected
import Init.ByCases
import Init.RCases
import Init.Data.Bool
import Anneal.MirWp
import Anneal.MirWp.V2ReturnMem
import Anneal.MirWp.V2StepShield

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp

/-- What the function computes. -/
def choose : Bool → Bool → Bool → Spec.Take
  | true, _, _ => .theirs
  | false, _, true => .ours
  | false, true, false => .ours
  | false, false, false => .neither

theorem run (a b c : Bool) :
    ∃ type, execProgV2 (entryProgForBody Captured.program 0) 30
      { args := [.bool a, .bool b, .bool c] }
      (fun out => out = .returned ⟨.enumVal type (choose a b c).number, ⟨[]⟩⟩) := by
  cases a <;> cases b <;> cases c <;> exact ⟨_, rfl⟩

theorem is_bool {v : Val} (h : checkValV2 v .bool = true) : ∃ b, v = .bool b := by
  cases v <;> first | exact ⟨_, rfl⟩ | (simp [checkValV2] at h)

theorem returns (a b c : Bool) :
    ∃ type, Spec.Returns Captured.program "rust-path-v1::take" [.bool a, .bool b, .bool c]
      (.enumVal type (choose a b c).number) := by
  have ⟨type, h⟩ := run a b c
  have ⟨_, behavior, ends, post⟩ := spec_and_behaviorV2_of_exec_eq h
  exact ⟨type, 0, _, rfl, by decide, ends, behavior, post _ rfl⟩

theorem loses_nothing : Spec.loses_nothing Captured.program := by
  intro File _ base ours theirs
  refine ⟨_, _, returns _ _ _, returns _ _ _, ?_⟩
  by_cases h1 : ours = base <;> by_cases h2 : theirs = base <;>
    by_cases h3 : ours = theirs <;>
    simp_all [choose, Spec.merged, eq_comm]

/-- It never fails, whatever a caller has in memory. -/
theorem is_safe (a b c : Bool) (memory : CallerMemory)
    (valid : ValidEntryArgsV2 Captured.body_0 ⟨[.bool a, .bool b, .bool c], memory⟩) :
    WellFormedV2 (entryProgForBody Captured.program 0)
      ⟨[.bool a, .bool b, .bool c], memory⟩ := by
  have start := initStateV2_ok_of (p := entryProgForBody Captured.program 0)
    (q := ⟨[.bool a, .bool b, .bool c], memory⟩) (body := Captured.body_0)
    rfl rfl valid.1 rfl rfl rfl rfl rfl rfl rfl rfl valid.2.1 valid.2.2.1 valid.2.2.2.1
  refine wellFormedV2_of_runsV2 (post := fun _ => True) start ⟨30, ?_⟩
  cases a <;> cases b <;> cases c <;> exact True.intro

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, loses_nothing⟩
  intro id body found
  cases id with
  | succ _ => cases found
  | zero =>
    cases found
    refine ⟨rfl, rfl, fun ⟨args, memory⟩ valid _ => ?_⟩
    have fits := valid.2.1
    match args, fits with
    | [], fits | [_], fits | [_, _], fits | _ :: _ :: _ :: _ :: _, fits =>
      simp [Captured.body_0, checkArgsMatchV2] at fits
    | [a, b, c], fits =>
      simp only [Captured.body_0, checkArgsMatchV2, List.drop, List.take, Bool.and_eq_true]
        at fits
      obtain ⟨_, rfl⟩ := is_bool fits.1
      obtain ⟨_, rfl⟩ := is_bool fits.2.1
      obtain ⟨_, rfl⟩ := is_bool fits.2.2.1
      exact is_safe _ _ _ _ valid

end Proof
