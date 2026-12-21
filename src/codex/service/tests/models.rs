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

#[tokio::test]
async fn account_supported_models_reads_single_account_catalog() {
    let base = fake_upstream(Arc::new(AtomicUsize::new(0))).await;
    let svc = service(base, &["one", "two", "bad"]);
    let result = svc.account_supported_models(2).await.unwrap();
    assert_eq!((result.succeeded, result.failed), (1, 0));
    let ids: Vec<_> = result.data.iter().map(|m| m.model.id.as_str()).collect();
    assert_eq!(ids, ["gpt-6.3-astra", "gpt-5.5"]);

    // 测试连接入口不区分启用/禁用，禁用账号仍查询自身清单
    svc.store.update(2, |a| a.disabled = true);
    assert_eq!(svc.account_supported_models(2).await.unwrap().data.len(), 2);

    assert!(svc.account_supported_models(3).await.is_err());
    assert!(matches!(
        svc.account_supported_models(99).await,
        Err(message) if message == "账号不存在"
    ));
}
