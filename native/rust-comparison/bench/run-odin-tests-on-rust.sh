#!/bin/bash
# Sends full saves and restores to Rust, everything else to Odin.
rs=${RS:?path of codelapse-rs built with --features crash-test}
od=${OD:?path of the Odin program built with -define:CODELAPSE_TEST=true}
ok=0
if [[ "$1" == snapshot && ( "$2" == create || "$2" == restore ) ]]; then ok=1
  for a in "$@"; do case "$a" in --json|--tags|--notes|--favorite|--backup) ;; --*) ok=0;; esac; done
  [[ "$2" == restore && -z "$3" ]] && ok=0
fi
if [[ $ok == 1 ]]; then
  [[ -e .snapshots/store/restore.journal ]] && env -u CODELAPSE_CRASH_AT -u CODELAPSE_FAIL_AT $od status >/dev/null
  if [[ "$2" == restore && -d .snapshots/store/snapshots ]] && grep -lq '"isSelective":true\|"imported":true' .snapshots/store/snapshots/*"$3"*.json 2>/dev/null; then exec $od "$@"; fi
  exec $rs "$@"
fi
exec $od "$@"
