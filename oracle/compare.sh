#!/usr/bin/env bash
# Compares this port with the original on every document under a directory.
#
#   oracle/compare.sh <okapi checkout> <directory> [json|html|xml|xliff|docx|xlsx|pptx]
#
# The checkout must have been built, including a classpath file:
#   mvn -DskipTests -pl applications/tikal -am install
#   mvn -pl applications/tikal dependency:build-classpath -Dmdep.outputFile=tikal.cp
#
# For each configuration it extracts every file with both programs and compares
# the XLIFF byte for byte. Then both merge a pseudo-translated XLIFF, and the
# strings in the results are compared. The port also has to return every file
# unchanged when nothing was translated, unless texts go from one column of a
# worksheet into another one. Okapi writes some DOCX files that are no
# well-formed XML, so for Office documents the text of each result is compared with the
# translation. The same is done for XML with the results of the port, which also have to
# be well-formed if the document was.
# For XLIFF, they must not change anything but targets, and a file without all of them gets the rest.
# Work files stay in oracle/.work. With OKAPI_REUSE=1, what Okapi wrote there for the same
# files is used again, and OKAPI_ONLY=<pattern> chooses configurations by name.
set -euo pipefail
okapi=$(realpath "$1") corpus=$(realpath "$2") format=${3:-json}
here=$(dirname "$(realpath "$0")") work=${OKAPI_WORK:-$(dirname "$(realpath "$0")")/.work}
classpath=$okapi/applications/tikal/target/classes:$(cat "$okapi/tikal.cp")
cargo build --release --quiet --manifest-path "$here/../Cargo.toml"
port=${CARGO_TARGET_DIR:-$here/../target}/release/okapi-rs
exec python3 "$here/compare.py" "$port" "$classpath" "$okapi" "$corpus" "$format" "$here/configs" "$work"
