#!/usr/bin/env bash
set -euo pipefail

diff -u src/bundled_helpers/lib.rs.txt rust_helpers/src/lib.rs
diff -u src/bundled_helpers/documentation.rs.txt rust_helpers/src/documentation.rs
diff -u src/bundled_helpers/expansion.rs.txt rust_helpers/src/expansion.rs
diff -u src/bundled_helpers/safety_comments.rs.txt rust_helpers/src/safety_comments.rs
diff -u src/bundled_helpers/lexical.rs.txt rust_helpers/src/lexical.rs
diff -u src/bundled_helpers/halstead.rs.txt rust_helpers/src/halstead.rs
diff -u src/bundled_helpers/rust_facts.rs.txt rust_helpers/src/bin/rust_facts.rs
diff -u src/bundled_helpers/ast_hasher.rs.txt rust_helpers/src/bin/ast_hasher.rs

echo "Bundled helper sources match the workspace helper crate."
