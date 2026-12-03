#!/usr/bin/env bash
# Run rust-anything in WSL with the core's classpath (ADR-011).
# Usage: PGCK_DIR=/path/to/pgcodekeeper-core bash tools/ra.sh <rust-anything args...>
# (on Windows, from WSL: the core is built with `mvn -DskipTests install` first)
set -euo pipefail
. ~/.tusk_env
cd "${PGCK_DIR:?set PGCK_DIR to a pgcodekeeper-core checkout}"
if [ ! -f target/cp-linux.txt ] || [ pom.xml -nt target/cp-linux.txt ]; then
  mvn -B -q dependency:build-classpath -Dmdep.outputFile=target/cp-linux.txt >&2
fi
export CLASSPATH="$PWD/target/classes:$(cat target/cp-linux.txt)"
exec rust-anything "$@"
