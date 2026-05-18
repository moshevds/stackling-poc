#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOG_DIR="$ROOT/.codex-tdd-loop"
IMPL_PROMPT="$ROOT/tools/prompts/tdd-implementation.md"
REFACTOR_PROMPT="$ROOT/tools/prompts/tdd-refactor.md"
SESSION_FILE="$LOG_DIR/session-id"

mkdir -p "$LOG_DIR"

MODEL="${CODEX_TDD_MODEL:-gpt-5.5}"
REASONING="${CODEX_TDD_REASONING:-xhigh}"
ITERATIONS="${CODEX_TDD_ITERATIONS:-39}"
START_ITERATION="${CODEX_TDD_START_ITERATION:-1}"
START_NEW_SESSION="${CODEX_TDD_START_NEW_SESSION:-1}"
SANDBOX="${CODEX_TDD_SANDBOX:-danger-full-access}"
SESSION_ID="${CODEX_TDD_SESSION_ID:-}"

if [[ -z "$SESSION_ID" && "$START_NEW_SESSION" != "1" && -f "$SESSION_FILE" ]]; then
  SESSION_ID="$(<"$SESSION_FILE")"
fi

COMMON_ARGS=(
  --model "$MODEL"
  --config "model_reasoning_effort=\"$REASONING\""
  --json
)

START_ARGS=(
  "${COMMON_ARGS[@]}"
  --cd "$ROOT"
  --sandbox "$SANDBOX"
)

timestamp() {
  date -u +"%Y-%m-%dT%H:%M:%SZ"
}

remember_session_from() {
  local log="$1"
  local discovered

  discovered="$(sed -n 's/.*"thread_id":"\([^"]*\)".*/\1/p' "$log" | head -n 1 || true)"
  if [[ -n "$discovered" ]]; then
    SESSION_ID="$discovered"
    printf '%s\n' "$SESSION_ID" > "$SESSION_FILE"
  fi
}

run_step() {
  local iteration_number="$1"
  local iteration_label="$2"
  local phase="$3"
  local prompt="$4"
  local output="$LOG_DIR/${iteration_label}-${phase}.last-message.txt"
  local log="$LOG_DIR/${iteration_label}-${phase}.jsonl"

  printf '[%s] iteration=%s phase=%s start\n' "$(timestamp)" "$iteration_label" "$phase" | tee -a "$LOG_DIR/loop.log"

  if [[ "$START_NEW_SESSION" == "1" && "$iteration_number" == "$START_ITERATION" && "$phase" == "implementation" ]]; then
    codex exec "${START_ARGS[@]}" --output-last-message "$output" - < "$prompt" 2>&1 | tee "$log"
    remember_session_from "$log"
  elif [[ -n "$SESSION_ID" ]]; then
    codex exec resume "$SESSION_ID" "${COMMON_ARGS[@]}" --output-last-message "$output" - < "$prompt" 2>&1 | tee "$log"
    remember_session_from "$log"
  else
    codex exec resume --last "${COMMON_ARGS[@]}" --output-last-message "$output" - < "$prompt" 2>&1 | tee "$log"
    remember_session_from "$log"
  fi

  printf '[%s] iteration=%s phase=%s end\n' "$(timestamp)" "$iteration_label" "$phase" | tee -a "$LOG_DIR/loop.log"
}

for ((iteration = START_ITERATION; iteration <= ITERATIONS; iteration++)); do
  iteration_label="$(printf "%02d" "$iteration")"
  run_step "$iteration" "$iteration_label" implementation "$IMPL_PROMPT"
  run_step "$iteration" "$iteration_label" refactor "$REFACTOR_PROMPT"
done

printf '[%s] completed %s TDD iterations\n' "$(timestamp)" "$ITERATIONS" | tee -a "$LOG_DIR/loop.log"
