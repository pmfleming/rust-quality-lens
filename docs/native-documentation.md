# Authored documentation and safety evidence

The native extractor evaluates authored Rust syntax, not the compiled public API.
Use its findings to locate maintenance obligations, not to certify API quality or
unsafe-code soundness. Reachability and generated API require separate compiler
or rustdoc evidence.

## Documentation denominator

Nonempty literal Rust doc attributes, including line/block doc comments, count as
documentation. `doc(hidden)` removes an item from the visible documentation scope;
it is not itself documentation. Empty attributes do not satisfy an obligation.
Public inherent methods, public fields, public-trait members, and enum variants
must not disappear merely because they are nested in another declaration.
Trait-implementation methods inherit the trait's API documentation rather than
creating an independent public documentation denominator. Documentation counters
are separate from the legacy item-only `public_api_count` used by calibrated
structural-risk and module-responsibility clone inputs; this documentation upgrade
does not silently recalibrate those inputs.

Crate documentation comes from crate-level attributes, not the appearance of
`//!` somewhere inside a string or nested module. Dynamic/generated documentation
and conditional/macro-generated surfaces must retain explicit unknown scope.
A complete authored inventory is still not proof of externally reachable API
coverage, useful examples, accurate invariants, or helpful prose.

## Safety contracts

A doc string containing the word “safety” is not a Safety section. An unsafe API
needs a real Markdown Safety heading with explanatory content, including public
unsafe inherent methods and unsafe trait members. These checks establish only
section structure, not the truth or adequacy of the invariants.

Unsafe block/impl rationales must be actual adjacent comments containing a
nonempty `SAFETY:` explanation. They can span more than three lines; a long
explanation must not cause a false positive. String literals containing comment
text are not comments. Intervening unrelated code must not donate its rationale
to a later unsafe operation.

## Regression evidence

`tests/style_doc_contract.rs` checks the published API/reliability artifacts through
the installed CLI interface. Helper tests cover lexical/documentation edge cases.
The two-project campaign additionally exercises Scratchpad's Windows
`WaitForMultipleObjects` rationale; this is syntax validation on Linux, not Windows
execution or a soundness proof. See `style-step-2-lens.md` and Scratchpad's
`docs/rqlens-style-step-2.md` for actual commands and limitations.
