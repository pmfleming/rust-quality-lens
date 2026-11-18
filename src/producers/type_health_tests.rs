use crate::facts::{FileFacts, ImplFact, TypeFact, TypeImplIndex};

#[test]
fn missing_type_constraints_do_not_mean_no_constraints() {
    let mut items = serde_json::json!({"types": [], "impls": [], "tests": []});
    assert!(serde_json::from_value::<crate::facts::FileItems>(items.clone()).is_err());
    items["type_identity_limitations"] = serde_json::json!([]);
    assert!(serde_json::from_value::<crate::facts::FileItems>(items).is_ok());
}

#[test]
fn type_implementations_are_package_and_target_local() -> anyhow::Result<()> {
    let mut facts = Vec::new();
    for (package, target, methods) in [("a", "lib", 1), ("b", "lib", 2), ("a", "bin", 4)] {
        let mut fact = FileFacts::test_fact("src/lib.rs", "lib");
        fact.package_name = package.to_string();
        fact.target_name = target.to_string();
        fact.items.types.push(TypeFact {
            type_name: "Widget".into(),
            qualified_name: "lib::Widget".into(),
            module_key: "lib".into(),
            path: fact.path.clone(),
            line: 1,
            kind: "struct".into(),
            shape: "unit".into(),
            field_count: 0,
            variant_count: 0,
            variant_field_count: 0,
            declaration_span: 1,
        });
        fact.items.impls.push(ImplFact {
            type_name: "Widget".into(),
            qualified_type_name: "Widget".into(),
            module_key: "lib".into(),
            path: fact.path.clone(),
            method_count: methods,
        });
        facts.push(fact);
    }
    let index = TypeImplIndex::new(&facts);
    for (fact, methods) in facts.iter().zip([1, 2, 4]) {
        let summary = index
            .get(fact, "lib::Widget")
            .ok_or_else(|| anyhow::anyhow!("expected package-local implementation"))?;
        assert_eq!(summary.method_count, methods);
        assert_eq!(summary.block_count, 1);
        let mut builder = super::Builder::default();
        builder.syntax_row(fact, &fact.items.types[0], &index, true);
        let row = &builder.rows[0];
        assert_eq!(row.method_count, Some(methods));
        assert_eq!(row.package_name, fact.package_name);
        assert_eq!(row.qualified_name, "lib::Widget");
        let spread = builder
            .components
            .iter()
            .find(|component| component.signal == "impl_spread")
            .ok_or_else(|| anyhow::anyhow!("impl spread component"))?;
        assert_eq!(spread.raw, 1.0);
    }
    Ok(())
}
