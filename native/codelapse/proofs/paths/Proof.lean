module
prelude
public import Expected
import Init.ByCases
import Init.RCases
import Init.Omega
import Init.TacticsExtra
import Init.Data.List.Lemmas
import Anneal.MirWp
import Anneal.MirWp.V2ReturnMem
import Anneal.MirWp.V2StepShield

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp
open Spec (names OnlyEnds lower IsGit Usable)

-- What the functions compute

inductive Name where
  | start | dot | dots | dotG | dotGi | git | g | gi | gitWord | gitTilde | other | bad

inductive Byte where
  | slash | never | dot | space | g | i | t | tilde | one | other

def Name.number : Name → Nat
  | .start => 0 | .dot => 1 | .dots => 2 | .dotG => 3 | .dotGi => 4 | .git => 5
  | .g => 6 | .gi => 7 | .gitWord => 8 | .gitTilde => 9 | .other => 10 | .bad => 11

def Byte.number : Byte → Nat
  | .slash => 0 | .never => 1 | .dot => 2 | .space => 3 | .g => 4 | .i => 5 | .t => 6
  | .tilde => 7 | .one => 8 | .other => 9

def byte (n : Nat) (windows : Bool) : Byte :=
  match n with
  | 0 => .never
  | 32 => .space
  | 46 => .dot
  | 47 => .slash
  | 49 => .one
  | 126 => .tilde
  | 103 | 71 => .g
  | 105 | 73 => .i
  | 116 | 84 => .t
  | 92 | 58 => if windows then .never else .other
  | _ => .other

def withEnd (name : Name) (windows : Bool) : Name :=
  if windows then name else .other

def read : Name → Byte → Bool → Name
  | _, .never, _ => .bad
  | .bad, _, _ => .bad
  | .start, .slash, _ | .dot, .slash, _ | .dots, .slash, _ | .git, .slash, _ => .bad
  | _, .slash, _ => .start
  | .start, .dot, _ => .dot
  | .dot, .dot, _ => .dots
  | .dots, .dot, w | .dots, .space, w | .start, .space, w | .dot, .space, w =>
    withEnd .dots w
  | .git, .dot, w | .git, .space, w | .gitTilde, .one, w => withEnd .git w
  | .start, .g, _ => .g
  | .dot, .g, _ => .dotG
  | .g, .i, _ => .gi
  | .dotG, .i, _ => .dotGi
  | .gi, .t, _ => .gitWord
  | .dotGi, .t, _ => .git
  | .gitWord, .tilde, _ => .gitTilde
  | _, _, _ => .other

def canEnd : Name → Bool
  | .start | .dot | .dots | .git | .bad => false
  | _ => true

-- The functions compute that

def isType : MirTy → EnumTy
  | .enum type => type
  | _ => ⟨0, .i8, false, .zeroSized, []⟩

abbrev nameType : EnumTy := isType Captured.ty_1
abbrev byteType : EnumTy := isType Captured.ty_0

def nameVal (name : Name) : Val := .enumVal nameType name.number
def byteVal (byte : Byte) : Val := .enumVal byteType byte.number
def raw (n : Nat) : Val := .scalar ⟨.i8, false, BitVec.ofNat 128 n⟩

/-- The function ends at this value, and at no fault whatever a caller has in memory. -/
def Runs (id : Nat) (body : Body) (args : List Val) (value : Val) : Prop :=
  execProgV2 (entryProgForBody Captured.program id) 40 { args := args }
    (fun out => out = .returned ⟨value, ⟨[]⟩⟩) ∧
  ∀ memory, execStateV2 (entryProgForBody Captured.program id) 40
    ⟨[⟨id, 0, 0, initLocalsLoop body args 0 body.locals, none, none, none⟩], memory,
      entryMemoryForArgsV2 memory ((body.locals.drop 1).take body.argumentCount) args⟩
    (fun _ => True)

theorem runs_end (name : Name) :
    Runs 2 Captured.body_2 [nameVal name] (.bool (canEnd name)) := by
  cases name <;> exact ⟨rfl, fun _ => True.intro⟩

theorem runs_with_end (name : Name) (windows : Bool) :
    Runs 3 Captured.body_3 [nameVal name, .bool windows] (nameVal (withEnd name windows)) := by
  cases windows <;> cases name <;> exact ⟨rfl, fun _ => True.intro⟩

/-- One theorem for each byte: all in one take too much memory. -/
abbrev Reads (byte : Byte) : Prop := ∀ (name : Name) (windows : Bool),
  Runs 1 Captured.body_1 [nameVal name, byteVal byte, .bool windows]
    (nameVal (read name byte windows))

local macro "each_name" : tactic =>
  `(tactic| (intro name windows
             cases windows <;> cases name <;> exact ⟨rfl, fun _ => True.intro⟩))

theorem reads_slash : Reads .slash := by each_name
theorem reads_never : Reads .never := by each_name
theorem reads_dot : Reads .dot := by each_name
theorem reads_space : Reads .space := by each_name
theorem reads_g : Reads .g := by each_name
theorem reads_i : Reads .i := by each_name
theorem reads_t : Reads .t := by each_name
theorem reads_tilde : Reads .tilde := by each_name
theorem reads_one : Reads .one := by each_name
theorem reads_other : Reads .other := by each_name

theorem runs_read : ∀ byte, Reads byte
  | .slash => reads_slash | .never => reads_never | .dot => reads_dot
  | .space => reads_space | .g => reads_g | .i => reads_i | .t => reads_t
  | .tilde => reads_tilde | .one => reads_one | .other => reads_other

/-- 32 bytes, from the given one. -/
abbrev Knows (first : Nat) : Prop := ∀ (n : Nat) (windows : Bool), n < 32 →
  Runs 0 Captured.body_0 [raw (first + n), .bool windows]
    (byteVal (byte (first + n) windows))

local macro "each_byte" : tactic =>
  `(tactic| (intro n windows small
             iterate 32
               (cases n; focus (cases windows <;> exact ⟨rfl, fun _ => True.intro⟩);
                rename_i n)
             exact absurd small (by omega)))

theorem knows_0 : Knows 0 := by each_byte
theorem knows_32 : Knows 32 := by each_byte
theorem knows_64 : Knows 64 := by each_byte
theorem knows_96 : Knows 96 := by each_byte
theorem knows_128 : Knows 128 := by each_byte
theorem knows_160 : Knows 160 := by each_byte
theorem knows_192 : Knows 192 := by each_byte
theorem knows_224 : Knows 224 := by each_byte

-- What that says about a whole path

/-- The rest of a name after a name that the pattern begins, and what can follow it. -/
def Matches (windows : Bool) : List Nat → List Nat → Prop
  | [], rest => if windows then OnlyEnds rest else rest = []
  | _ :: _, [] => False
  | each :: pattern, byte :: rest => lower byte = each ∧ Matches windows pattern rest

theorem only_ends_nil : OnlyEnds [] := fun _ h => nomatch h

theorem only_ends_cons (byte : Nat) (rest : List Nat) :
    OnlyEnds (byte :: rest) ↔ (byte = 46 ∨ byte = 32) ∧ OnlyEnds rest := by
  simp [OnlyEnds]

theorem matches_iff (windows : Bool) (pattern name : List Nat) :
    Matches windows pattern name ↔ ∃ start ends, name = start ++ ends ∧
      start.map lower = pattern ∧ (if windows then OnlyEnds ends else ends = []) := by
  induction pattern generalizing name with
  | nil =>
    constructor
    · intro h; exact ⟨[], name, rfl, rfl, h⟩
    · rintro ⟨start, ends, rfl, h, e⟩
      cases start with
      | nil => exact e
      | cons _ _ => cases h
  | cons each pattern ih =>
    cases name with
    | nil =>
      constructor
      · intro h; cases h
      · rintro ⟨start, ends, h, m, _⟩
        cases start with
        | nil => cases m
        | cons _ _ => cases h
    | cons byte rest =>
      constructor
      · rintro ⟨h, m⟩
        obtain ⟨start, ends, rfl, m, e⟩ := (ih rest).1 m
        exact ⟨byte :: start, ends, rfl, by simp [h, m], e⟩
      · rintro ⟨start, ends, h, m, e⟩
        cases start with
        | nil => cases m
        | cons _ start =>
          cases h
          simp only [List.map_cons, List.cons.injEq] at m
          exact ⟨m.1, (ih _).2 ⟨start, ends, rfl, m.2, e⟩⟩

theorem is_git_iff (windows : Bool) (name : List Nat) :
    IsGit windows name ↔ Matches windows [46, 103, 105, 116] name ∨
      (windows = true ∧ Matches windows [103, 105, 116, 126, 49] name) := by
  simp only [matches_iff]
  constructor
  · rintro ⟨start, ends, h, ⟨e, m⟩ | ⟨w, e, m | m⟩⟩
    · refine .inl ⟨start, ends, h, m, ?_⟩
      cases windows
      · exact e
      · exact e ▸ only_ends_nil
    · exact .inl ⟨start, ends, h, m, by simpa [w] using e⟩
    · exact .inr ⟨w, start, ends, h, m, by simpa [w] using e⟩
  · rintro (⟨start, ends, h, m, e⟩ | ⟨w, start, ends, h, m, e⟩)
    · cases windows
      · exact ⟨start, ends, h, .inl ⟨e, m⟩⟩
      · exact ⟨start, ends, h, .inr ⟨rfl, e, .inl m⟩⟩
    · subst w
      exact ⟨start, ends, h, .inr ⟨rfl, e, .inr m⟩⟩

/-- No byte that cannot be in a name. -/
def Clean (windows : Bool) (name : List Nat) : Prop :=
  ¬ 0 ∈ name ∧ (windows = true → ¬ 92 ∈ name ∧ ¬ 58 ∈ name)

/-- What the rest of a name must be, after what was read of it. -/
def Rest (windows : Bool) : Name → List Nat → Prop
  | .start, rest => rest ≠ [] ∧ rest ≠ [46] ∧ rest ≠ [46, 46] ∧
    ¬ Matches windows [46, 103, 105, 116] rest ∧
    (windows = true → ¬ Matches windows [103, 105, 116, 126, 49] rest ∧ ¬ OnlyEnds rest)
  | .dot, rest => rest ≠ [] ∧ rest ≠ [46] ∧ ¬ Matches windows [103, 105, 116] rest ∧
    (windows = true → ¬ OnlyEnds rest)
  | .dots, rest => rest ≠ [] ∧ (windows = true → ¬ OnlyEnds rest)
  | .dotG, rest => ¬ Matches windows [105, 116] rest
  | .dotGi, rest => ¬ Matches windows [116] rest
  | .git, rest => ¬ Matches windows [] rest
  | .g, rest => windows = true → ¬ Matches windows [105, 116, 126, 49] rest
  | .gi, rest => windows = true → ¬ Matches windows [116, 126, 49] rest
  | .gitWord, rest => windows = true → ¬ Matches windows [126, 49] rest
  | .gitTilde, rest => windows = true → ¬ Matches windows [49] rest
  | .other, _ => True
  | .bad, _ => False

theorem usable_iff (windows : Bool) (name : List Nat) :
    Usable windows name ↔ Clean windows name ∧ Rest windows .start name := by
  constructor
  · intro ⟨empty, here, above, zero, git, on_windows⟩
    rw [is_git_iff] at git
    refine ⟨⟨zero, fun w => ⟨(on_windows w).1, (on_windows w).2.1⟩⟩, empty, here, above,
      fun m => git (.inl m), fun w => ⟨fun m => git (.inr ⟨w, m⟩), (on_windows w).2.2⟩⟩
  · intro ⟨⟨zero, clean⟩, empty, here, above, git, on_windows⟩
    refine ⟨empty, here, above, zero, ?_, fun w => ⟨(clean w).1, (clean w).2, (on_windows w).2⟩⟩
    rw [is_git_iff]
    rintro (m | ⟨w, m⟩)
    · exact git m
    · exact (on_windows w).1 m

/-- What is known of a byte by its meaning. -/
def Means (windows : Bool) (n : Nat) : Byte → Prop
  | .slash => n = 47
  | .never => n = 0 ∨ (windows = true ∧ (n = 92 ∨ n = 58))
  | .dot => n = 46
  | .space => n = 32
  | .g => n ≠ 0 ∧ n ≠ 92 ∧ n ≠ 58 ∧ n ≠ 46 ∧ n ≠ 32 ∧ n ≠ 47 ∧ lower n = 103
  | .i => n ≠ 0 ∧ n ≠ 92 ∧ n ≠ 58 ∧ n ≠ 46 ∧ n ≠ 32 ∧ n ≠ 47 ∧ lower n = 105
  | .t => n ≠ 0 ∧ n ≠ 92 ∧ n ≠ 58 ∧ n ≠ 46 ∧ n ≠ 32 ∧ n ≠ 47 ∧ lower n = 116
  | .tilde => n = 126
  | .one => n = 49
  | .other => n ≠ 0 ∧ (windows = true → n ≠ 92 ∧ n ≠ 58) ∧ n ≠ 46 ∧ n ≠ 32 ∧ n ≠ 47 ∧
    lower n ≠ 46 ∧ lower n ≠ 103 ∧ lower n ≠ 105 ∧ lower n ≠ 116 ∧ lower n ≠ 126 ∧
    lower n ≠ 49

theorem means (n : Nat) (windows : Bool) : Means windows n (byte n windows) := by
  unfold byte
  split
  case h_15 =>
    simp only [Means, lower]
    simp only [imp_false] at *
    refine ⟨by omega, fun _ => ⟨by omega, by omega⟩, by omega, by omega, by omega, ?_⟩
    split <;> omega
  all_goals
    first | (simp [Means, lower]; done) | (cases windows <;> simp [Means, lower])

theorem lower_dot : lower 46 = 46 := rfl
theorem lower_space : lower 32 = 32 := rfl
theorem lower_tilde : lower 126 = 126 := rfl
theorem lower_one : lower 49 = 49 := rfl

/-- One byte more of a name. -/
theorem goes_on (windows : Bool) (name : Name) (n : Nat) (rest : List Nat) (h : n ≠ 47) :
    (Clean windows (n :: rest) ∧ Rest windows name (n :: rest)) ↔
      (Clean windows rest ∧ Rest windows (read name (byte n windows) windows) rest) := by
  have m := means n windows
  generalize byte n windows = b at m
  cases b
  case slash => exact absurd m h
  case never =>
    have : ¬ Clean windows (n :: rest) := by
      rcases m with rfl | ⟨rfl, rfl | rfl⟩ <;> simp [Clean]
    simp [this, read, Rest]
  all_goals
    simp only [Means] at m
    cases windows <;> cases name <;> first | subst m | skip
  all_goals
    simp_all [Clean, read, Rest, withEnd, Matches, only_ends_cons, lower_dot, lower_space,
      lower_tilde, lower_one, @eq_comm Nat 0, @eq_comm Nat 92, @eq_comm Nat 58]
  all_goals
    exact fun _ _ _ more empty => more (empty ▸ only_ends_nil)

/-- What the loop over a path computes. -/
def accepts (windows : Bool) : Name → List Nat → Bool
  | name, [] => canEnd name
  | name, n :: rest => accepts windows (read name (byte n windows) windows) rest

theorem at_end (windows : Bool) (name : Name) :
    canEnd name = true ↔ Clean windows [] ∧ Rest windows name [] := by
  cases windows <;> cases name <;>
    simp [canEnd, Clean, Rest, Matches, only_ends_nil]

theorem bad_stays (windows : Bool) (path : List Nat) : accepts windows .bad path = false := by
  induction path with
  | nil => rfl
  | cons n rest ih =>
    have : read .bad (byte n windows) windows = .bad := by
      cases byte n windows <;> rfl
    rw [accepts, this, ih]

theorem after_slash (name : Name) (windows : Bool) :
    read name .slash windows = if canEnd name then .start else .bad := by
  cases name <;> rfl

theorem accepts_iff (windows : Bool) (path : List Nat) : ∀ name,
    ∃ first others, names path = first :: others ∧
      (accepts windows name path = true ↔
        (Clean windows first ∧ Rest windows name first) ∧
          ∀ each, each ∈ others → Usable windows each) := by
  induction path with
  | nil =>
    intro name
    exact ⟨[], [], rfl, by simp [accepts, at_end windows]⟩
  | cons n rest ih =>
    intro name
    by_cases slash : n = 47
    · subst slash
      refine ⟨[], names rest, rfl, ?_⟩
      obtain ⟨first, others, split, h⟩ := ih .start
      show accepts windows (read name .slash windows) rest = true ↔ _
      rw [after_slash, ← at_end]
      cases canEnd name
      · simp [bad_stays]
      · simp [h, split, usable_iff windows first]
    · obtain ⟨first, others, split, h⟩ := ih (read name (byte n windows) windows)
      refine ⟨n :: first, others, by simp [names, slash, split], ?_⟩
      rw [goes_on windows name n first slash, ← h]
      rfl

theorem accepts_usable (windows : Bool) (path : List Nat) :
    accepts windows .start path = true ↔
      ∀ name, name ∈ names path → Usable windows name := by
  obtain ⟨first, others, split, h⟩ := accepts_iff windows path .start
  simp [h, split, usable_iff windows first]

-- What the functions answer, put together

/-- The 32 bytes from each of these are all bytes. -/
theorem runs_byte (n : Nat) (windows : Bool) (small : n < 256) :
    Runs 0 Captured.body_0 [raw n, .bool windows] (byteVal (byte n windows)) := by
  have at_place (first : Nat) (knows : Knows first) (from_here : first ≤ n)
      (to_there : n < first + 32) :
      Runs 0 Captured.body_0 [raw n, .bool windows] (byteVal (byte n windows)) := by
    have h := knows (n - first) windows (by omega)
    rwa [show first + (n - first) = n by omega] at h
  if h : n < 32 then exact at_place 0 knows_0 (by omega) (by omega)
  else if h : n < 64 then exact at_place 32 knows_32 (by omega) (by omega)
  else if h : n < 96 then exact at_place 64 knows_64 (by omega) (by omega)
  else if h : n < 128 then exact at_place 96 knows_96 (by omega) (by omega)
  else if h : n < 160 then exact at_place 128 knows_128 (by omega) (by omega)
  else if h : n < 192 then exact at_place 160 knows_160 (by omega) (by omega)
  else if h : n < 224 then exact at_place 192 knows_192 (by omega) (by omega)
  else exact at_place 224 knows_224 (by omega) (by omega)

theorem returns {id : Nat} {body : Body} {args : List Val} {value : Val} {name : String}
    (runs : Runs id body args value)
    (found : Trusted.MirSemantics.getElem? Captured.program.bodies id = some body)
    (named : body.identity = name) : Spec.Returns Captured.program name args value := by
  have ⟨_, behavior, ends, post⟩ := spec_and_behaviorV2_of_exec_eq runs.1
  exact ⟨id, body, found, named, ends, behavior, post _ rfl⟩

theorem answers (windows : Bool) (path : List Nat) :
    (∀ byte, byte ∈ path → byte < 256) → ∀ name,
      Spec.Answers Captured.program windows (nameVal name) path (accepts windows name path) := by
  induction path with
  | nil => exact fun _ name => returns (runs_end name) rfl (by decide)
  | cons n rest ih =>
    intro small name
    exact ⟨_, _, returns (runs_byte n windows (small n (by simp))) rfl (by decide),
      returns (runs_read (byte n windows) name windows) rfl (by decide),
      ih (fun byte h => small byte (by simp [h])) _⟩

theorem is_start (value : Val) (h : Spec.IsStart Captured.program value) :
    value = nameVal .start := by
  obtain ⟨id, body, type, found, named, first, rfl⟩ := h
  match id, found with
  | 0, found => cases found; exact absurd named (by decide)
  | 1, found => cases found; cases first; rfl
  | 2, found => cases found; exact absurd named (by decide)
  | 3, found => cases found; exact absurd named (by decide)
  | _ + 4, found => cases found

theorem refuses_what_leaves : Spec.refuses_what_leaves Captured.program := by
  refine ⟨⟨_, 1, _, nameType, rfl, by decide, rfl, rfl⟩, fun windows path start small h => ?_⟩
  rw [is_start start h]
  exact ⟨_, answers windows path small .start, accepts_usable windows path⟩

-- No function can fail, whatever its caller has in memory

theorem is_bool {v : Val} (h : checkValV2 v .bool = true) : ∃ b, v = .bool b := by
  cases v <;> first | exact ⟨_, rfl⟩ | (simp [checkValV2] at h)

theorem is_choice {v : Val} {type : EnumTy} (h : checkValV2 v (.enum type) = true) :
    ∃ n, v = .enumVal type n ∧ n < type.discriminants.length := by
  cases v <;> try (simp [checkValV2] at h; done)
  rename_i own n
  simp only [checkValV2, checkVal, Val.ty?] at h
  split at h
  case h_2 => cases h
  case h_1 found =>
    split at found
    case isFalse => cases found
    case isTrue fits =>
      cases found
      cases mirTy_beq_sound _ _ h
      exact ⟨n, rfl, Nat.le_of_ble_eq_true (Bool.and_eq_true _ _ ▸ fits).2⟩

theorem is_name {v : Val} (h : checkValV2 v Captured.ty_1 = true) : ∃ name, v = nameVal name := by
  obtain ⟨n, rfl, small⟩ := is_choice h
  match n, small with
  | 0, _ => exact ⟨.start, rfl⟩
  | 1, _ => exact ⟨.dot, rfl⟩
  | 2, _ => exact ⟨.dots, rfl⟩
  | 3, _ => exact ⟨.dotG, rfl⟩
  | 4, _ => exact ⟨.dotGi, rfl⟩
  | 5, _ => exact ⟨.git, rfl⟩
  | 6, _ => exact ⟨.g, rfl⟩
  | 7, _ => exact ⟨.gi, rfl⟩
  | 8, _ => exact ⟨.gitWord, rfl⟩
  | 9, _ => exact ⟨.gitTilde, rfl⟩
  | 10, _ => exact ⟨.other, rfl⟩
  | 11, _ => exact ⟨.bad, rfl⟩
  | n + 12, small => exact absurd small (Nat.not_lt_of_le (Nat.le_add_left 12 n))

theorem is_meaning {v : Val} (h : checkValV2 v Captured.ty_0 = true) :
    ∃ byte, v = byteVal byte := by
  obtain ⟨n, rfl, small⟩ := is_choice h
  match n, small with
  | 0, _ => exact ⟨.slash, rfl⟩
  | 1, _ => exact ⟨.never, rfl⟩
  | 2, _ => exact ⟨.dot, rfl⟩
  | 3, _ => exact ⟨.space, rfl⟩
  | 4, _ => exact ⟨.g, rfl⟩
  | 5, _ => exact ⟨.i, rfl⟩
  | 6, _ => exact ⟨.t, rfl⟩
  | 7, _ => exact ⟨.tilde, rfl⟩
  | 8, _ => exact ⟨.one, rfl⟩
  | 9, _ => exact ⟨.other, rfl⟩
  | n + 10, small => exact absurd small (Nat.not_lt_of_le (Nat.le_add_left 10 n))

theorem is_byte {v : Val} (h : checkValV2 v (.int .i8 false) = true) :
    ∃ n, v = raw n ∧ n < 256 := by
  cases v <;> try (simp [checkValV2] at h; done)
  rename_i own
  simp only [checkValV2, checkVal, Val.ty?] at h
  split at h
  case h_2 => cases h
  case h_1 found =>
    split at found
    case isFalse => cases found
    case isTrue fits =>
      cases found
      have same := mirTy_beq_sound _ _ h
      obtain ⟨width, signed, bits⟩ := own
      cases same
      have same := eq_of_beq fits
      have small : bits.toNat < 256 := by
        have h := congrArg BitVec.toNat same
        simp only [toNat_truncateBits] at h
        exact h ▸ Nat.mod_lt _ (by decide)
      have again : bits = BitVec.ofNat 128 bits.toNat :=
        bitVec_eq_of_toNat_eq (Nat.mod_eq_of_lt bits.isLt).symm
      exact ⟨bits.toNat, congrArg (fun bits => Val.scalar ⟨.i8, false, bits⟩) again, small⟩

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, refuses_what_leaves⟩
  intro id body found
  match id, found with
  | _ + 4, found => cases found
  | 0, found =>
    cases found
    refine ⟨rfl, rfl, fun ⟨args, memory⟩ valid _ => ?_⟩
    have fits := valid.2.1
    match args, fits with
    | [], fits | [_], fits | _ :: _ :: _ :: _, fits =>
      simp [Captured.body_0, checkArgsMatchV2] at fits
    | [a, b], fits =>
      simp only [Captured.body_0, checkArgsMatchV2, List.drop, List.take, Bool.and_eq_true]
        at fits
      obtain ⟨n, rfl, small⟩ := is_byte fits.1
      obtain ⟨windows, rfl⟩ := is_bool fits.2.1
      exact wellFormedV2_of_runsV2 (post := fun _ => True)
        (initStateV2_ok_of (p := entryProgForBody Captured.program 0) (body := Captured.body_0)
          rfl rfl valid.1 rfl rfl rfl rfl rfl rfl rfl rfl valid.2.1 valid.2.2.1
          valid.2.2.2.1) ⟨40, (runs_byte n windows small).2 memory⟩
  | 1, found =>
    cases found
    refine ⟨rfl, rfl, fun ⟨args, memory⟩ valid _ => ?_⟩
    have fits := valid.2.1
    match args, fits with
    | [], fits => cases fits
    | [_], fits | [_, _], fits | _ :: _ :: _ :: _ :: _, fits =>
      have fits : checkArgsMatchV2 _ [Captured.ty_1, Captured.ty_0, .bool] = true := fits
      simp [checkArgsMatchV2] at fits
    | [a, b, c], fits =>
      have fits : checkArgsMatchV2 [a, b, c] [Captured.ty_1, Captured.ty_0, .bool] = true :=
        fits
      simp only [checkArgsMatchV2, Bool.and_eq_true] at fits
      obtain ⟨name, rfl⟩ := is_name fits.1
      obtain ⟨byte, rfl⟩ := is_meaning fits.2.1
      obtain ⟨windows, rfl⟩ := is_bool fits.2.2.1
      exact wellFormedV2_of_runsV2 (post := fun _ => True)
        (initStateV2_ok_of (p := entryProgForBody Captured.program 1) (body := Captured.body_1)
          rfl rfl valid.1 rfl rfl rfl rfl rfl rfl rfl rfl valid.2.1 valid.2.2.1
          valid.2.2.2.1) ⟨40, (runs_read byte name windows).2 memory⟩
  | 2, found =>
    cases found
    refine ⟨rfl, rfl, fun ⟨args, memory⟩ valid _ => ?_⟩
    have fits := valid.2.1
    match args, fits with
    | [], fits | _ :: _ :: _, fits => simp [Captured.body_2, checkArgsMatchV2] at fits
    | [a], fits =>
      simp only [Captured.body_2, checkArgsMatchV2, List.drop, List.take, Bool.and_eq_true]
        at fits
      obtain ⟨name, rfl⟩ := is_name fits.1
      exact wellFormedV2_of_runsV2 (post := fun _ => True)
        (initStateV2_ok_of (p := entryProgForBody Captured.program 2) (body := Captured.body_2)
          rfl rfl valid.1 rfl rfl rfl rfl rfl rfl rfl rfl valid.2.1 valid.2.2.1
          valid.2.2.2.1) ⟨40, (runs_end name).2 memory⟩
  | 3, found =>
    cases found
    refine ⟨rfl, rfl, fun ⟨args, memory⟩ valid _ => ?_⟩
    have fits := valid.2.1
    match args, fits with
    | [], fits | [_], fits | _ :: _ :: _ :: _, fits =>
      simp [Captured.body_3, checkArgsMatchV2] at fits
    | [a, b], fits =>
      simp only [Captured.body_3, checkArgsMatchV2, List.drop, List.take, Bool.and_eq_true]
        at fits
      obtain ⟨name, rfl⟩ := is_name fits.1
      obtain ⟨windows, rfl⟩ := is_bool fits.2.1
      exact wellFormedV2_of_runsV2 (post := fun _ => True)
        (initStateV2_ok_of (p := entryProgForBody Captured.program 3) (body := Captured.body_3)
          rfl rfl valid.1 rfl rfl rfl rfl rfl rfl rfl rfl valid.2.1 valid.2.2.1
          valid.2.2.2.1) ⟨40, (runs_with_end name windows).2 memory⟩

end Proof
