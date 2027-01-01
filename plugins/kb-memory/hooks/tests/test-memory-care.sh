#!/usr/bin/env bash
# test-memory-care.sh - the weekly care of the memories (plugins/kb-memory/care):
# at most three proposals, never one twice, no message when there is nothing, and
# a model that can do nothing but answer.
#
# Fake `kb`, `claude` and `omp` on PATH; python3 is real. Synthetic data only.
#
# Runnable standalone:  bash plugins/kb-memory/hooks/tests/test-memory-care.sh
set -u
here="$(cd "$(dirname "$0")" && pwd)"
PYTHONDONTWRITEBYTECODE=1 exec python3 "$here/memory_care_test.py"
