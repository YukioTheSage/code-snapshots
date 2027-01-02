module
prelude
public import Expected
import Init.ByCases
import Init.RCases
import Init.Omega
import Init.Data.BitVec.Lemmas
import Init.Data.Int.Order
import Anneal.MirWp

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp Anneal.Framework.StepWp
open Spec (I64 number Jump parent CameFrom InOrder)

-- The numbers

theorem below (n : I64) : (BitVec.ofNat 128 n.toNat).toNat = n.toNat := by
  have := n.isLt
  exact Nat.mod_eq_of_lt (by omega)

theorem decoded (n : I64) :
    decodeScalar ⟨.i64, true, BitVec.ofNat 128 n.toNat⟩ = n.toInt := by
  have size := n.isLt
  by_cases half : n.toNat < 2 ^ 63
  · rw [decodeScalar_signed_of_lt_half (by rw [below]; exact half), below]
    simp only [BitVec.toInt_eq_toNat_cond]
    rw [ite_eq_left (by omega)]
    rfl
  · rw [decodeScalar_signed_of_ge_half (by rw [below]; exact Nat.le_of_not_lt half)
      (by rw [below]; exact size), below]
    simp only [BitVec.toInt_eq_toNat_cond]
    have : intWidthModulus .i64 = 2 ^ 64 := rfl
    rw [this]
    omega

theorem le_is (a b : I64) :
    evalBinOp .le (number a) (number b) = .ok (.bool (decide (a.toInt ≤ b.toInt))) := by
  simp only [number, (evalBinOp_cmp_eq _ _ _ _).2.2.2.1, decoded]

theorem fits (n : I64) : checkVal (number n) (.int .i64 true) = true := by
  apply checkVal_scalar_of_toNat_lt
  rw [below]
  exact n.isLt

-- What the functions do, step by step

/-- From this state the function returns this value. -/
def Goes (p : Program) (state : State) (value : Val) : Prop :=
  ∃ fuel, execState p fuel state (fun out => out = .returned ⟨value, ⟨[]⟩⟩)

theorem goes_on {p : Program} {state next : State} {value : Val}
    (step : evalStep p 0 state = .step next) (rest : Goes p next value) :
    Goes p state value := by
  have ⟨fuel, rest⟩ := rest
  refine ⟨fuel + 1, ?_⟩
  dsimp only [execState, execOutcomeState, execStepOutcome]
  rw [execStepPred_succ_iff, step]
  exact rest

theorem ends {p : Program} {state : State} {value : Val}
    (step : evalStep p 0 state = .done (.returned ⟨value, ⟨[]⟩⟩)) : Goes p state value := by
  refine ⟨0 + 1, ?_⟩
  dsimp only [execState, execOutcomeState, execStepOutcome]
  rw [execStepPred_succ_iff, step]

/-- An assignment to a variable of its own. -/
theorem assigns {p : Program} {id block line : Nat} {body : Body} {code : BasicBlock}
    {target : Nat} {what : Rvalue} {type : MirTy} {value : Val} {old : Option Val}
    {locals between after : List LocalSlot}
    (is_body : Trusted.MirSemantics.getElem? p.bodies id = some body)
    (is_code : Trusted.MirSemantics.getElem? body.basicBlocks block = some code)
    (is_line : Trusted.MirSemantics.getElem? code.statements line =
      some (.assign (Place.mk target []) what))
    (is_type : Trusted.MirSemantics.getElem? body.locals target = some type)
    (gives : evalRvalue body.locals locals entryMemory type what =
      .ok (value, between, entryMemory))
    (fits : checkVal value type = true)
    (there : Trusted.MirSemantics.getElem? between target = some (.immediate old))
    (set : setElem? between target (.immediate (some value)) = some after) :
    evalStep p 0 (mkState block line locals id) = .step (mkState block (line + 1) after id) := by
  simp [evalStep, mkState, activeFrameBody, is_body, is_code, is_line, evalStatement, is_type,
    gives, writePlace, fits, there, set, attachCallers]

theorem compares {types : List MirTy} {locals second after : List LocalSlot}
    {memory : MemoryState} {type : MirTy} {op : BinOp} {left right : Operand}
    {a b result : Val}
    (is_a : evalPrimitiveOperand types locals memory left = .ok (a, second, memory))
    (is_b : evalPrimitiveOperand types second memory right = .ok (b, after, memory))
    (is : evalBinOp op a b = .ok result) :
    evalRvalue types locals memory type (.binaryOp op left right) =
      .ok (result, after, memory) := by
  simp [evalRvalue, is_a, is_b, is]

/-- One step after the other. Only what depends on the numbers is not plain computing. -/
macro "walk" : tactic => `(tactic|
  repeat first
    | exact ends rfl
    | refine goes_on rfl ?_
    | refine goes_on (assigns rfl rfl rfl rfl rfl (by first | assumption | rfl) rfl rfl) ?_
    | refine goes_on (assigns rfl rfl rfl rfl (compares rfl rfl (by assumption)) rfl rfl rfl) ?_)

theorem way_goes (s a e : I64) :
    Goes (entryProgForBody Captured.program 0)
      (mkState 0 0 (initLocalsLoop Captured.body_0 [number s, number a, number e] 0
        Captured.body_0.locals) 0)
      (.bool (decide (a.toInt ≤ s.toInt) && decide (s.toInt ≤ e.toInt))) := by
  have := fits s
  have := fits a
  have := fits e
  have := le_is a s
  have := le_is s e
  generalize number s = s', number a = a', number e = e' at *
  generalize decide (a.toInt ≤ s.toInt) = first, decide (s.toInt ≤ e.toInt) = second at *
  cases first <;> walk

theorem end_goes (a t e : I64) :
    Goes (entryProgForBody Captured.program 1)
      (mkState 0 0 (initLocalsLoop Captured.body_1 [number a, number t, number e] 0
        Captured.body_1.locals) 1)
      (number (if a.toInt ≤ e.toInt then t else e)) := by
  have := fits a
  have := fits t
  have := fits e
  have := le_is a e
  by_cases h : a.toInt ≤ e.toInt <;> simp only [h, decide_true, decide_false, ite_true, ite_false] at * <;>
    generalize number a = a', number t = t', number e = e' at * <;> walk

theorem starts {id : Nat} {body : Body} {args : List Val} {value : Val}
    (is_body : Trusted.MirSemantics.getElem? Captured.program.bodies id = some body)
    (admitted : BodyStaticAdmitted (entryProgForBody Captured.program id) body = true)
    (fit : ValidEntryArgs body args)
    (goes : Goes (entryProgForBody Captured.program id)
      (mkState 0 0 (initLocalsLoop body args 0 body.locals) id) value) :
    WellFormed (entryProgForBody Captured.program id) { args := args } ∧
      Spec.Returns Captured.program body.identity args value := by
  have ⟨fuel, goes⟩ := goes
  have run : execProg (entryProgForBody Captured.program id) fuel { args := args }
      (fun out => out = .returned ⟨value, ⟨[]⟩⟩) := by
    unfold execProg
    rw [initState_eq_ok (p := entryProgForBody Captured.program id) is_body admitted fit]
    exact goes
  have ⟨safe, behavior, ends, post⟩ := spec_and_behavior_of_wp_eq (wpProg_of_execProg run)
  exact ⟨safe, id, body, is_body, rfl, ends, behavior, post _ rfl⟩

theorem three_fit (a b c : I64) :
    checkArgsMatch [number a, number b, number c]
      [.int .i64 true, .int .i64 true, .int .i64 true] = true := by
  simp [checkArgsMatch, fits]

theorem way (s a e : I64) :
    WellFormed (entryProgForBody Captured.program 0)
        { args := [number s, number a, number e] } ∧
      Spec.Returns Captured.program "rust-path-v1::is_on_way"
        [number s, number a, number e]
        (.bool (decide (a.toInt ≤ s.toInt) && decide (s.toInt ≤ e.toInt))) := by
  have name : Captured.body_0.identity = "rust-path-v1::is_on_way" := by decide
  rw [← name]
  exact starts rfl rfl (three_fit s a e) (way_goes s a e)

theorem end_before (a t e : I64) :
    WellFormed (entryProgForBody Captured.program 1)
        { args := [number a, number t, number e] } ∧
      Spec.Returns Captured.program "rust-path-v1::end_before"
        [number a, number t, number e] (number (if a.toInt ≤ e.toInt then t else e)) := by
  have name : Captured.body_1.identity = "rust-path-v1::end_before" := by decide
  rw [← name]
  exact starts rfl rfl (three_fit a t e) (end_goes a t e)

-- What that means for a history

/-- What the loop answers. -/
def answer (s : I64) : I64 → List Jump → Bool
  | e, [] => decide ((BitVec.intMin 64).toInt ≤ s.toInt) && decide (s.toInt ≤ e.toInt)
  | e, jump :: older =>
    if (decide (jump.at_.toInt ≤ s.toInt) && decide (s.toInt ≤ e.toInt)) = true then true
    else answer s (if jump.at_.toInt ≤ e.toInt then jump.to else e) older

theorem answers (s : I64) (jumps : List Jump) :
    ∀ e, Spec.Answers Captured.program s e jumps (answer s e jumps) := by
  induction jumps with
  | nil => exact fun e => (way _ _ _).2
  | cons jump older ih =>
    intro e
    refine ⟨_, (way _ _ _).2, ?_⟩
    unfold answer
    split
    · rfl
    · exact ⟨_, (end_before _ _ _).2, ih _⟩

theorem parent_lt {jumps : List Jump} (order : InOrder jumps) (n : Int) :
    parent jumps n < n := by
  induction jumps with
  | nil => simp only [parent]; omega
  | cons jump older ih =>
    simp only [parent]
    split
    · have := order.1; omega
    · exact ih order.2.2

theorem came_le {jumps : List Jump} (order : InOrder jumps) {n old : Int}
    (came : CameFrom jumps n old) : old ≤ n := by
  induction came with
  | itself => exact Int.le_refl _
  | @earlier n old _ ih => have := parent_lt order n; omega

/-- Jumps after the end do not matter. -/
theorem same_before {some_ others : List Jump} (order : InOrder some_) {n old : Int}
    (came : CameFrom some_ n old) :
    ∀ e, n ≤ e → (∀ m, m ≤ e → parent some_ m = parent others m) → CameFrom others n old := by
  induction came with
  | itself => intros; exact .itself _
  | @earlier n old _ ih =>
    intro e le same
    have := parent_lt order n
    refine .earlier ?_
    rw [← same _ le]
    exact ih e (by omega) same

/-- Without a jump in between, each came from the one before. -/
theorem straight {jumps : List Jump} (n : Nat) :
    ∀ e old : Int, e - old = n → (∀ m, old < m → m ≤ e → parent jumps m = m - 1) →
      ∀ older, CameFrom jumps old older → CameFrom jumps e older := by
  induction n with
  | zero =>
    intro e old far _ older came
    have : e = old := by omega
    rw [this]
    exact came
  | succ n ih =>
    intro e old far none_ older came
    refine .earlier ?_
    rw [none_ e (by omega) (Int.le_refl _)]
    exact ih (e - 1) old (by omega) (fun m h1 h2 => none_ m h1 (by omega)) older came

theorem passes {jumps : List Jump} {e old : Int} (came : CameFrom jumps e old) :
    ∀ at_, old < at_ → at_ ≤ e → (∀ m, at_ < m → m ≤ e → parent jumps m = m - 1) →
      CameFrom jumps (parent jumps at_) old := by
  induction came with
  | itself => intros; omega
  | @earlier n old came ih =>
    intro at_ h1 h2 none_
    by_cases h : n = at_
    · rw [← h]; exact came
    · have := none_ n (by omega) (Int.le_refl _)
      exact ih at_ h1 (by omega) (fun m h3 h4 => none_ m h3 (by omega))

theorem no_jump {jumps : List Jump} {m : Int}
    (none_ : ∀ other, other ∈ jumps → other.at_.toInt < m) : parent jumps m = m - 1 := by
  induction jumps with
  | nil => rfl
  | cons jump older ih =>
    simp only [parent]
    have := none_ jump (.head _)
    rw [ite_eq_right (by omega)]
    exact ih (fun other is => none_ other (.tail _ is))

theorem answer_is_right (s : I64) (jumps : List Jump) :
    ∀ e, InOrder jumps → (answer s e jumps = true ↔ CameFrom jumps e.toInt s.toInt) := by
  induction jumps with
  | nil =>
    intro e order
    have least : (BitVec.intMin 64).toInt ≤ s.toInt := by
      have h : (BitVec.intMin 64).toInt = -2 ^ 63 := by decide
      rw [h]
      have := s.isLt
      simp only [BitVec.toInt_eq_toNat_cond]
      split <;> omega
    simp only [answer, least, decide_true, Bool.true_and, decide_eq_true_eq]
    constructor
    · intro le
      exact straight (e.toInt - s.toInt).toNat _ _ (by omega) (fun _ _ _ => rfl) _ (.itself _)
    · exact came_le order
  | cons jump older ih =>
    intro e order
    have ⟨back, sorted, order_older⟩ := order
    simp only [answer, Bool.and_eq_true, decide_eq_true_eq]
    by_cases h : jump.at_.toInt ≤ e.toInt
    · have none_ : ∀ m, jump.at_.toInt < m → m ≤ e.toInt →
          parent (jump :: older) m = m - 1 := by
        intro m h1 _
        refine no_jump (fun other is => ?_)
        cases is with
        | head => exact h1
        | tail _ is => have := sorted other is; omega
      have here : parent (jump :: older) jump.at_.toInt = jump.to.toInt := by simp [parent]
      have same : ∀ m, m ≤ jump.to.toInt → parent (jump :: older) m = parent older m := by
        intro m _
        simp only [parent]
        rw [ite_eq_right (by omega)]
      split
      · next found =>
        simp only [true_iff]
        exact straight (e.toInt - s.toInt).toNat _ _ (by omega)
          (fun m h1 h2 => none_ m (by omega) h2) _ (.itself _)
      · next lost =>
        rw [ih _ order_older]
        constructor
        · intro came
          refine straight (e.toInt - jump.at_.toInt).toNat _ _ (by omega) none_ _ (.earlier ?_)
          rw [here]
          exact same_before order_older came _ (Int.le_refl _) (fun m le => (same m le).symm)
        · intro came
          have := came_le order came
          have came := passes came _ (by omega) h none_
          rw [here] at came
          exact same_before order came _ (Int.le_refl _) same
    · have same : ∀ m, m ≤ e.toInt → parent (jump :: older) m = parent older m := by
        intro m _
        simp only [parent]
        rw [ite_eq_right (by omega)]
      rw [ite_eq_right (by omega), ite_eq_right h, ih _ order_older]
      constructor
      · intro came
        exact same_before order_older came _ (Int.le_refl _) (fun m le => (same m le).symm)
      · intro came
        exact same_before order came _ (Int.le_refl _) same

theorem knows_the_way : Spec.knows_the_way Captured.program :=
  fun jumps s order => ⟨_, answers s jumps _, answer_is_right s jumps _ order⟩

-- For any arguments

theorem is_number {v : Val} (h : checkVal v (.int .i64 true) = true) : ∃ n, v = number n := by
  have ⟨bits, same, is⟩ := checkVal_int_iff.mp h
  have small : bits.toNat < 2 ^ 64 := by
    rw [← is, toNat_truncateBits]
    exact Nat.mod_lt _ (by decide)
  refine ⟨BitVec.ofNat 64 bits.toNat, ?_⟩
  have whole : (BitVec.ofNat 64 bits.toNat).toNat = bits.toNat := Nat.mod_eq_of_lt small
  rw [same, number, whole]
  exact congrArg (fun bits => Val.scalar ⟨.i64, true, bits⟩)
    (bitVec_eq_of_toNat_eq (Nat.mod_eq_of_lt bits.isLt).symm)

theorem are_numbers {args : List Val}
    (h : checkArgsMatch args [.int .i64 true, .int .i64 true, .int .i64 true] = true) :
    ∃ a b c, args = [number a, number b, number c] := by
  match args, h with
  | [], h | [_], h | [_, _], h | _ :: _ :: _ :: _ :: _, h => simp [checkArgsMatch] at h
  | [a, b, c], h =>
    simp only [checkArgsMatch, Bool.and_eq_true] at h
    obtain ⟨_, rfl⟩ := is_number h.1
    obtain ⟨_, rfl⟩ := is_number h.2.1
    obtain ⟨_, rfl⟩ := is_number h.2.2.1
    exact ⟨_, _, _, rfl⟩

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, knows_the_way⟩
  intro id body found
  match id, found with
  | 0, found =>
    cases found
    refine ⟨rfl, rfl, fun args valid _ => ?_⟩
    obtain ⟨_, _, _, rfl⟩ := are_numbers valid
    exact (way _ _ _).1
  | 1, found =>
    cases found
    refine ⟨rfl, rfl, fun args valid _ => ?_⟩
    obtain ⟨_, _, _, rfl⟩ := are_numbers valid
    exact (end_before _ _ _).1
  | _ + 2, found => cases found

end Proof
