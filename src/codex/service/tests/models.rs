use super::*;

#[tokio::test]
async fn account_models_only_queries_bound_enabled_accounts() {
    let base = fake_upstream(Arc::new(AtomicUsize::new(0))).await;
    let svc = service(base, &["one", "two", "bad"]);
    let result = svc.account_models(Some(&[1])).await;
    assert_eq!((result.succeeded, result.failed), (1, 0));
    assert_eq!(result.data.len(), 1);
    assert_eq!(result.data[0].model.id, "gpt-5.5");

    svc.store.update(2, |a| a.disabled = true);
    for ids in [&[2, 99][..], &[]] {
        let result = svc.account_models(Some(ids)).await;
        assert_eq!((result.succeeded, result.failed), (0, 0));
        assert!(result.data.is_empty());
    }
}
