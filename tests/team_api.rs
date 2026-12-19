mod common;

use common::*;
use futures_core::Stream;
use lettermint::types::{
    ApiTokenSource, BuiltInTeamRole, CreateInboundRuleRequest, CreateTeamInviteData,
    CreateTeamInviteDataProjectAccess, CreateTeamRoleData, DeleteTeamRoleQuery, DkimMode,
    DkimTransitionPhase, DkimTransitionType, DnsRecordPurpose, DnsVerificationScope,
    DuplicateTeamRoleData, GetDomainQueryIncludeItem, GetStatsQuery, InboundMalwareKind,
    InboundRuleAction, InboundSenderType, InboundUnmatchedAction, ListDomainsQuery,
    ListDomainsQuerySortItem, ListProjectApiTokensQuery, ListProjectApiTokensQuerySortItem,
    ListTeamApiTokensQuery, ListTeamApiTokensQuerySortItem, ListTeamInvitesQuery,
    ListTeamMembersQuery, ListWebhookDeliveriesQuery, MessageEventType, MessageStatus,
    ProjectAccessScope, ProjectTrackingDomainVerificationResponse, RbacPermission,
    RescheduleMessageRequest, ResendMessageRequest, RouteType, StoreDomainData,
    StoreProjectApiTokenData, StoreRouteData, StoreTeamApiTokenData, StoreWebhookData,
    TestWebhookData, UpdateInboundRuleRequest, UpdateProjectTrackingDomainData, UpdateRouteData,
    UpdateRouteInboundSettingsData, UpdateTeamApiTokenData, UpdateTeamInviteData,
    UpdateTeamInviteDataProjectAccess, UpdateTeamRoleData, UpdateWebhookData,
    WebhookDeliveryStatus, WebhookEvent, WebhookScope,
};
use lettermint::{Error, SendOptions};
use serde_json::{Value, json};

fn page(items: Value, next_cursor: Option<&str>) -> Reply {
    Reply::json(
        200,
        json!({"data": items, "path": "https://api.example.test/v1/domains", "per_page": 2, "next_cursor": next_cursor, "next_page_url": null, "prev_cursor": null, "prev_page_url": null}),
    )
}

fn domain(id: &str) -> Value {
    json!({"id": id, "domain": format!("{id}.example.com"), "status": "verified", "dkim_mode": "managed_cname", "rotation_ready": true, "status_changed_at": null, "created_at": "2026-10-01T00:00:00Z"})
}

#[tokio::test]
async fn list_sends_typed_query_parameters() {
    let transport = MockTransport::new();
    transport.reply(page(json!([domain("d1")]), None));
    let client = team_client(&transport);
    let page = client
        .domains()
        .list(&ListDomainsQuery {
            page_size: Some(30),
            sort: Some(vec![ListDomainsQuerySortItem::CreatedAtDesc]),
            filter_status: Some("verified".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page.data[0].domain, "d1.example.com");
    assert_eq!(page.per_page, 2);
    assert_eq!(page.next_cursor, None);
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(
        target(&request),
        "/domains?page%5Bsize%5D=30&sort=-created_at&filter%5Bstatus%5D=verified"
    );
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);
}

#[tokio::test]
async fn path_parameters_are_encoded_and_checked() {
    let transport = MockTransport::new();
    transport.always(Reply::json(200, json!({"message": "ok"})));
    let client = team_client(&transport);
    client
        .domains()
        .verify_dns_record("a/b c", "r?1")
        .await
        .unwrap();
    let request = transport.last();
    assert_eq!(
        target(&request),
        "/domains/a%2Fb%20c/dns-records/r%3F1/verify"
    );
    assert_eq!(request.method, http::Method::POST);
    // A POST without a request body sends no body and no content type.
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);

    let before = transport.count();
    for id in ["", ".", ".."] {
        let error = client.domains().delete(id).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`domain_id`"), "{error}");
    }
    assert_eq!(transport.count(), before);
}

fn dkim_record(id: &str, purpose: &str, scope: &str) -> Value {
    json!({"id": id, "type": "CNAME", "hostname": format!("{id}._domainkey"), "fqdn": format!("{id}._domainkey.acme.com"), "content": format!("{id}.dkim.lettermint.test"), "status": "pending", "purpose": purpose, "verification_scope": scope, "required_for_verification": false, "verified_at": null, "last_checked_at": null})
}

fn dkim_domain(dkim_mode: &str, transition: Value) -> Value {
    let mut domain = domain("d1");
    domain["dkim_mode"] = json!(dkim_mode);
    domain["dkim_transition"] = transition;
    domain
}

#[tokio::test]
async fn dkim_upgrade_start_activate_and_cancel() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    let mut started = dkim_domain(
        "legacy_txt",
        json!({"type": "legacy_upgrade", "state": "awaiting_dns", "completes_after": null}),
    );
    started["dns_records"] = json!([
        dkim_record("lm1", "dkim_primary", "migration"),
        dkim_record("lm2", "dkim_secondary", "migration"),
    ]);
    transport.reply(Reply::json(
        202,
        json!({"data": started, "message": "DKIM upgrade started."}),
    ));
    let response = client.domains().start_dkim_upgrade("d/1").await.unwrap();
    assert_eq!(response.message, "DKIM upgrade started.");
    assert_eq!(response.data.dkim_mode, DkimMode::LegacyTxt);
    let transition = response.data.dkim_transition.flatten().unwrap();
    assert_eq!(transition.r#type, DkimTransitionType::LegacyUpgrade);
    assert_eq!(transition.state, DkimTransitionPhase::AwaitingDns);
    assert_eq!(transition.completes_after, None);
    let records = response.data.dns_records.unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].purpose, DnsRecordPurpose::DkimPrimary);
    assert_eq!(
        records[0].verification_scope,
        DnsVerificationScope::Migration
    );
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/domains/d%2F1/dkim/upgrade");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);

    // A domain that already uses managed DKIM answers 200 without a transition.
    transport.reply(Reply::json(
        200,
        json!({"data": dkim_domain("managed_cname", Value::Null), "message": "The domain already uses managed DKIM."}),
    ));
    let response = client.domains().start_dkim_upgrade("d1").await.unwrap();
    assert_eq!(response.data.dkim_mode, DkimMode::ManagedCname);
    assert_eq!(response.data.dkim_transition, Some(None));

    transport.reply(Reply::json(
        200,
        json!({"data": dkim_domain("legacy_txt", json!({"type": "legacy_upgrade", "state": "grace_period", "completes_after": "2026-12-09T10:00:00Z"})), "message": "DKIM upgrade activated."}),
    ));
    let response = client.domains().activate_dkim_upgrade("d1").await.unwrap();
    let transition = response.data.dkim_transition.flatten().unwrap();
    assert_eq!(transition.state, DkimTransitionPhase::GracePeriod);
    assert_eq!(
        transition.completes_after.as_deref(),
        Some("2026-12-09T10:00:00Z")
    );
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/domains/d1/dkim/upgrade/activate");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    // A domain without the field (an older response) decodes as None.
    let mut cancelled = domain("d1");
    cancelled["dkim_mode"] = json!("legacy_txt");
    transport.reply(Reply::json(
        200,
        json!({"data": cancelled, "message": "DKIM upgrade cancelled."}),
    ));
    let response = client.domains().cancel_dkim_upgrade("d1").await.unwrap();
    assert_eq!(response.message, "DKIM upgrade cancelled.");
    assert_eq!(response.data.dkim_transition, None);
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/domains/d1/dkim/upgrade");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn dkim_key_rotation() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    transport.reply(Reply::json(
        202,
        json!({"data": dkim_domain("managed_cname", json!({"type": "rotation", "state": "preparing", "completes_after": null})), "message": "DKIM key rotation started."}),
    ));
    let response = client.domains().rotate_dkim_key("d1").await.unwrap();
    assert_eq!(response.message, "DKIM key rotation started.");
    let transition = response.data.dkim_transition.flatten().unwrap();
    assert_eq!(transition.r#type, DkimTransitionType::Rotation);
    assert_eq!(transition.state, DkimTransitionPhase::Preparing);
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/domains/d1/dkim/rotate");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    // An unknown state from a newer API version is kept.
    transport.reply(Reply::json(
        202,
        json!({"data": dkim_domain("managed_cname", json!({"type": "rotation", "state": "publishing", "completes_after": null})), "message": "DKIM key rotation started."}),
    ));
    let response = client.domains().rotate_dkim_key("d1").await.unwrap();
    let transition = response.data.dkim_transition.flatten().unwrap();
    assert_eq!(transition.state.as_str(), "publishing");
}

#[tokio::test]
async fn dkim_errors_expose_the_code() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let cases = [
        ("DKIM_UPGRADE_UNAVAILABLE", "start"),
        ("DKIM_UPGRADE_NOT_READY", "activate"),
        ("NO_DKIM_UPGRADE", "activate"),
        ("DKIM_UPGRADE_IN_GRACE_PERIOD", "cancel"),
        ("DKIM_ROTATION_UNAVAILABLE", "rotate"),
    ];
    for (code, method) in cases {
        transport.reply(Reply::json(
            422,
            json!({"error": {"code": code, "message": "The domain is not in the right state."}}),
        ));
        let domains = client.domains();
        let error = match method {
            "start" => domains.start_dkim_upgrade("d1").await,
            "activate" => domains.activate_dkim_upgrade("d1").await,
            "cancel" => domains.cancel_dkim_upgrade("d1").await,
            _ => domains.rotate_dkim_key("d1").await,
        }
        .unwrap_err();
        assert!(matches!(error, Error::Validation(_)), "{code}: {error:?}");
        assert_eq!(error.code(), Some(code));
        assert_eq!(error.status(), Some(422));
    }

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client
        .domains()
        .rotate_dkim_key("missing")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
}

#[tokio::test]
async fn dkim_methods_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    for id in ["", ".", ".."] {
        let domains = client.domains();
        for error in [
            domains.start_dkim_upgrade(id).await.unwrap_err(),
            domains.activate_dkim_upgrade(id).await.unwrap_err(),
            domains.cancel_dkim_upgrade(id).await.unwrap_err(),
            domains.rotate_dkim_key(id).await.unwrap_err(),
        ] {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`domain_id`"), "{error}");
        }
    }

    let error = sending_client(&transport)
        .domains()
        .rotate_dkim_key("d1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

#[tokio::test]
async fn reactivate_posts_without_a_body() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    let mut reactivated = dkim_domain("managed_cname", Value::Null);
    reactivated["status_changed_at"] = json!("2026-12-19T10:00:00Z");
    reactivated["deactivated_at"] = Value::Null;
    reactivated["dns_records"] = json!([
        dkim_record("lm1", "dkim_primary", "required"),
        dkim_record("lm2", "dkim_secondary", "required"),
    ]);
    transport.reply(Reply::json(
        200,
        json!({"data": reactivated, "message": "Domain reactivated."}),
    ));
    let response = client.domains().reactivate("d/1").await.unwrap();
    assert_eq!(response.message, "Domain reactivated.");
    assert_eq!(response.data.id, "d1");
    assert_eq!(
        response.data.status_changed_at.as_deref(),
        Some("2026-12-19T10:00:00Z")
    );
    assert_eq!(response.data.deactivated_at, Some(None));
    let records = response.data.dns_records.unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].purpose, DnsRecordPurpose::DkimSecondary);
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/domains/d%2F1/reactivate");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);

    // An active domain answers 200 and nothing changes.
    transport.reply(Reply::json(
        200,
        json!({"data": domain("d1"), "message": "The domain is already active."}),
    ));
    let response = client.domains().reactivate("d1").await.unwrap();
    assert_eq!(response.data.status_changed_at, None);
    assert_eq!(response.data.deactivated_at, None);
}

#[tokio::test]
async fn reactivate_errors_expose_the_code() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    transport.reply(Reply::json(
        422,
        json!({"error": {"code": "DOMAIN_REACTIVATION_UNAVAILABLE", "message": "This domain cannot be reactivated."}}),
    ));
    let error = client.domains().reactivate("d1").await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(error.status(), Some(422));
    assert_eq!(error.code(), Some("DOMAIN_REACTIVATION_UNAVAILABLE"));

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client.domains().reactivate("missing").await.unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
    assert_eq!(error.code(), Some("RESOURCE_NOT_FOUND"));

    // Verifying the DNS records of an inactive domain is a conflict.
    transport.reply(Reply::json(
        409,
        json!({"error": {"code": "DOMAIN_INACTIVE", "message": "Reactivate the domain first."}}),
    ));
    let error = client.domains().verify_dns_records("d1").await.unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(error.code(), Some("DOMAIN_INACTIVE"));
}

#[tokio::test]
async fn reactivate_checks_its_path_parameter_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    for id in ["", ".", ".."] {
        let error = client.domains().reactivate(id).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`domain_id`"), "{error}");
    }

    let error = sending_client(&transport)
        .domains()
        .reactivate("d1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

#[tokio::test]
async fn domains_expose_when_they_became_inactive() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut inactive = domain("d1");
    inactive["deactivated_at"] = json!("2026-12-01T00:00:00Z");
    transport.reply(page(json!([inactive.clone(), domain("d2")]), None));
    let page = client.domains().list(&Default::default()).await.unwrap();
    assert_eq!(
        page.data[0].deactivated_at,
        Some(Some("2026-12-01T00:00:00Z".into()))
    );
    assert_eq!(page.data[1].deactivated_at, None);

    inactive["dkim_selector_prefix"] = json!("acme");
    transport.reply(Reply::json(200, inactive));
    let domain = client
        .domains()
        .retrieve("d1", &Default::default())
        .await
        .unwrap();
    assert_eq!(
        domain.deactivated_at,
        Some(Some("2026-12-01T00:00:00Z".into()))
    );
    assert_eq!(domain.dkim_selector_prefix.as_deref(), Some("acme"));
}

#[tokio::test]
async fn bodies_queries_and_text_responses() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(201, domain("d2")));
    client
        .domains()
        .create(&StoreDomainData {
            domain: "d2.example.com".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"domain": "d2.example.com"})
    );

    let mut created = domain("d2");
    created["dkim_selector_prefix"] = json!("acme");
    transport.reply(Reply::json(201, created));
    let created = client
        .domains()
        .create(&StoreDomainData {
            domain: "d2.example.com".into(),
            dkim_selector_prefix: Some(Some("acme".into())),
        })
        .await
        .unwrap();
    assert_eq!(created.dkim_selector_prefix.as_deref(), Some("acme"));
    assert_eq!(
        body_json(&transport.last()),
        json!({"domain": "d2.example.com", "dkim_selector_prefix": "acme"})
    );

    transport.reply(Reply::json(200, domain("d2")));
    client
        .domains()
        .retrieve(
            "d2",
            &lettermint::types::GetDomainQuery {
                include: Some(vec![
                    GetDomainQueryIncludeItem::DnsRecords,
                    GetDomainQueryIncludeItem::Projects,
                ]),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        target(&transport.last()),
        "/domains/d2?include=dnsRecords%2Cprojects"
    );

    transport.reply(Reply::text(200, "text/html; charset=UTF-8", "<p>Hi</p>"));
    assert_eq!(client.messages().html("m1").await.unwrap(), "<p>Hi</p>");
    transport.reply(Reply::text(
        200,
        "message/rfc822",
        "Subject: Hi\r\n\r\nBody",
    ));
    assert_eq!(
        client.messages().source("m1").await.unwrap(),
        "Subject: Hi\r\n\r\nBody"
    );

    transport.reply(Reply::json(
        200,
        json!({"message_id": "m1", "status": "scheduled", "scheduled_at": "2026-10-21T09:00:00Z"}),
    ));
    let scheduled = client
        .messages()
        .reschedule(
            "m1",
            &RescheduleMessageRequest {
                scheduled_at: "2026-10-21T09:00:00Z".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(scheduled.status, Some(MessageStatus::Scheduled));
    let request = transport.last();
    assert_eq!(request.method, http::Method::PATCH);
    assert_eq!(
        body_json(&request),
        json!({"scheduled_at": "2026-10-21T09:00:00Z"})
    );

    transport.reply(Reply::json(200, json!({"daily": [], "totals": {}})));
    let _ = client
        .stats()
        .retrieve(&GetStatsQuery {
            from: "2026-10-01".into(),
            to: "2026-10-31".into(),
            project_id: None,
            include_machine: Some(true),
        })
        .await;
    assert_eq!(
        target(&transport.last()),
        "/stats?from=2026-10-01&to=2026-10-31&include_machine=1"
    );
}

#[tokio::test]
async fn delete_with_204_returns_unit() {
    let transport = MockTransport::new();
    transport.reply(Reply::empty(204));
    team_client(&transport)
        .projects()
        .report_forwarding()
        .delete("p1")
        .await
        .unwrap();
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/projects/p1/report-forwarding");
}

#[tokio::test]
async fn process_takes_an_idempotency_key_and_sends_no_body() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        202,
        json!({"data": {"message_id": "m1", "status": "processing"}}),
    ));
    let _ = team_client(&transport)
        .messages()
        .process("m1", SendOptions::new().idempotency_key("process-m1"))
        .await;
    let request = transport.last();
    assert_eq!(target(&request), "/messages/m1/process");
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "idempotency-key"), Some("process-m1"));
}

#[tokio::test]
async fn resend_posts_the_recipients_with_an_idempotency_key() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        202,
        json!({"message_id": "m2", "status": "pending"}),
    ));
    let pending = team_client(&transport)
        .messages()
        .resend(
            "m1",
            &ResendMessageRequest {
                recipients: Some(vec!["jane@example.com".into()]),
            },
            SendOptions::new().idempotency_key("resend-m1"),
        )
        .await
        .unwrap();
    assert_eq!(pending.message_id, "m2");
    assert_eq!(pending.status, "pending");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/messages/m1/resend");
    assert_eq!(
        header(&request, "authorization"),
        Some(format!("Bearer {TEAM_TOKEN}").as_str())
    );
    assert_eq!(header(&request, "idempotency-key"), Some("resend-m1"));
    assert_eq!(
        body_json(&request),
        json!({"recipients": ["jane@example.com"]})
    );
}

#[tokio::test]
async fn resend_to_every_recipient_sends_an_empty_object() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        202,
        json!({"message_id": "m2", "status": "pending"}),
    ));
    // A sending-only client can resend the email it sent.
    sending_client(&transport)
        .messages()
        .resend("m1", &Default::default(), SendOptions::new())
        .await
        .unwrap();
    let request = transport.last();
    assert_eq!(target(&request), "/messages/m1/resend");
    assert_eq!(body_json(&request), json!({}));
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(header(&request, "x-lettermint-token"), Some(SENDING_TOKEN));
    assert_eq!(header(&request, "idempotency-key"), None);

    let error = sending_client(&transport)
        .messages()
        .resend("..", &Default::default(), SendOptions::new())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert_eq!(transport.count(), 1);
}

#[tokio::test]
async fn resend_after_the_content_expired_is_an_api_error() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        410,
        json!({"error": {"code": "MESSAGE_CONTENT_UNAVAILABLE", "message": "The content of this message is no longer available."}}),
    ));
    let error = team_client(&transport)
        .messages()
        .resend("m1", &Default::default(), SendOptions::new())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Api(_)), "{error:?}");
    assert_eq!(error.status(), Some(410));
    assert_eq!(error.code(), Some("MESSAGE_CONTENT_UNAVAILABLE"));
    assert_eq!(
        error.api_error().unwrap().message(),
        "The content of this message is no longer available."
    );
}

#[tokio::test]
async fn iterate_follows_cursors() {
    let transport = MockTransport::new();
    transport.reply(page(json!([domain("d1"), domain("d2")]), Some("c2")));
    transport.reply(page(json!([domain("d3")]), Some("c3")));
    transport.reply(page(json!([]), None));
    let client = team_client(&transport);
    let mut domains = client.domains().iterate(&ListDomainsQuery {
        page_size: Some(2),
        ..Default::default()
    });
    let mut ids = Vec::new();
    while let Some(domain) = domains.next().await {
        ids.push(domain.unwrap().id);
    }
    assert_eq!(ids, ["d1", "d2", "d3"]);
    let targets: Vec<String> = transport
        .requests()
        .iter()
        .map(|r| target(r).to_owned())
        .collect();
    assert_eq!(
        targets,
        [
            "/domains?page%5Bsize%5D=2",
            "/domains?page%5Bsize%5D=2&page%5Bcursor%5D=c2",
            "/domains?page%5Bsize%5D=2&page%5Bcursor%5D=c3"
        ]
    );
}

#[tokio::test]
async fn iterate_stops_on_a_repeated_cursor_and_requests_lazily() {
    let transport = MockTransport::new();
    transport.reply(page(json!([domain("d1")]), Some("same")));
    transport.reply(page(json!([domain("d2")]), Some("same")));
    let client = team_client(&transport);
    let mut domains = client.domains().iterate(&Default::default());
    assert_eq!(transport.count(), 0);
    assert_eq!(domains.next().await.unwrap().unwrap().id, "d1");
    assert_eq!(transport.count(), 1);
    assert_eq!(domains.next().await.unwrap().unwrap().id, "d2");
    assert!(domains.next().await.is_none());
    assert_eq!(transport.count(), 2);
}

fn webhook(id: &str, scope: &str) -> Value {
    json!({"id": id, "scope": scope, "project_ids": ["p1"], "route_ids": [], "route_id": null, "name": "Hook", "url": "https://hooks.example.test/lm", "has_basic_auth": false, "events": ["message.delivered"], "enabled": true, "include_machine_events": false, "delivery_mode_filter": "all", "last_called_at": null, "created_at": "2026-10-01T00:00:00Z", "updated_at": "2026-10-01T00:00:00Z"})
}

#[tokio::test]
async fn webhooks_send_and_decode_the_exclusion_scopes() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    let mut created = webhook("w1", "except_projects");
    created["secret"] = json!("secret-value");
    transport.reply(Reply::json(
        201,
        json!({"data": created, "message": "Webhook created."}),
    ));
    let created = client
        .webhooks()
        .create(&StoreWebhookData {
            name: "Hook".into(),
            url: "https://hooks.example.test/lm".into(),
            events: vec![WebhookEvent::MessageDelivered],
            scope: Some(Some(WebhookScope::ExceptProjects)),
            project_ids: Some(vec!["p1".into()]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(created.data.scope, WebhookScope::ExceptProjects);
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "Hook", "url": "https://hooks.example.test/lm", "events": ["message.delivered"], "scope": "except_projects", "project_ids": ["p1"]})
    );

    transport.reply(Reply::json(
        200,
        json!({"data": webhook("w1", "except_routes"), "message": "Webhook updated."}),
    ));
    let updated = client
        .webhooks()
        .update(
            "w1",
            &UpdateWebhookData {
                scope: Some(WebhookScope::ExceptRoutes),
                route_ids: Some(vec!["r1".into()]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.data.scope, WebhookScope::ExceptRoutes);
    assert_eq!(
        body_json(&transport.last()),
        json!({"scope": "except_routes", "route_ids": ["r1"]})
    );

    transport.reply(Reply::json(200, webhook("w1", "except_projects")));
    let retrieved = client.webhooks().retrieve("w1").await.unwrap();
    assert_eq!(retrieved.scope, WebhookScope::ExceptProjects);
}

#[tokio::test]
async fn webhook_test_sends_no_body() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        200,
        json!({"message": "Test webhook dispatched.", "delivery_id": "x1"}),
    ));
    let response = team_client(&transport)
        .webhooks()
        .test("w/1")
        .await
        .unwrap();
    assert_eq!(response.delivery_id, "x1");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/webhooks/w%2F1/test");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);
}

#[tokio::test]
async fn webhook_test_with_sends_a_sample_event() {
    let transport = MockTransport::new();
    transport.always(Reply::json(
        200,
        json!({"message": "Test webhook dispatched.", "delivery_id": "x2"}),
    ));
    let client = team_client(&transport);
    let webhooks = client.webhooks();

    let response = webhooks
        .test_with(
            "w1",
            &TestWebhookData {
                event: Some(WebhookEvent::MessageDelivered),
                email: Some(Some("jane@example.com".into())),
            },
        )
        .await
        .unwrap();
    assert_eq!(response.message, "Test webhook dispatched.");
    assert_eq!(response.delivery_id, "x2");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/webhooks/w1/test");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(
        body_json(&request),
        json!({"event": "message.delivered", "email": "jane@example.com"})
    );

    // Only the event: the API picks the address.
    webhooks
        .test_with(
            "w1",
            &TestWebhookData {
                event: Some(WebhookEvent::MessageInbound),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"event": "message.inbound"})
    );

    // Some(None) sends null.
    webhooks
        .test_with(
            "w1",
            &TestWebhookData {
                email: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({"email": null}));

    // The default sends an empty object: a `webhook.test` delivery.
    webhooks.test_with("w1", &Default::default()).await.unwrap();
    assert_eq!(body_json(&transport.last()), json!({}));
}

#[tokio::test]
async fn webhook_test_with_errors_and_checks() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let body = TestWebhookData {
        event: Some(WebhookEvent::MessageHardBounced),
        ..Default::default()
    };
    for id in ["", ".", ".."] {
        let error = client.webhooks().test_with(id, &body).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`webhook_id`"), "{error}");
    }
    let error = sending_client(&transport)
        .webhooks()
        .test_with("w1", &body)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);

    transport.reply(Reply::json(
        422,
        json!({"message": "The selected event is invalid.", "errors": {"event": ["The selected event is invalid."]}}),
    ));
    let error = client.webhooks().test_with("w1", &body).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(error.status(), Some(422));
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["event"],
        vec!["The selected event is invalid.".to_owned()]
    );

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client
        .webhooks()
        .test_with("missing", &body)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
}

#[tokio::test]
async fn deliveries_decode_the_connection_error_status() {
    let transport = MockTransport::new();
    let mut delivery = delivery_detail(None);
    delivery["status"] = json!("connection_error");
    delivery["http_status_code"] = Value::Null;
    transport.reply(Reply::json(200, delivery));
    let delivery = team_client(&transport)
        .webhooks()
        .deliveries()
        .retrieve("w1", "x1")
        .await
        .unwrap();
    assert_eq!(delivery.status, WebhookDeliveryStatus::ConnectionError);
    assert_eq!(delivery.http_status_code, None);
}

#[tokio::test]
async fn webhook_lists_use_the_cursor_parameter() {
    let transport = MockTransport::new();
    let delivery = |id: &str| json!({"id": id, "webhook_id": "w1", "event_type": "message.delivered", "source_scope": "team", "source_project_id": null, "source_route_id": null, "status": "success", "sandbox": false, "attempt_number": 1, "http_status_code": 200, "duration_ms": 12, "delivered_at": null, "created_at": "2026-10-01T00:00:00Z"});
    transport.reply(page(json!([delivery("x1")]), Some("n2")));
    transport.reply(page(json!([delivery("x2")]), None));
    let client = team_client(&transport);
    let mut deliveries = client
        .webhooks()
        .deliveries()
        .iterate("w1", &ListWebhookDeliveriesQuery::default());
    let mut seen = 0;
    while let Some(item) = deliveries.next().await {
        item.unwrap();
        seen += 1;
    }
    assert_eq!(seen, 2);
    assert_eq!(
        target(&transport.last()),
        "/webhooks/w1/deliveries?cursor=n2"
    );
}

fn delivery_detail(next_retry_at: Option<Value>) -> Value {
    let mut delivery = json!({"id": "x1", "webhook_id": "w1", "event_type": "message.delivered", "source_scope": "team", "source_project_id": null, "source_route_id": null, "status": "failed", "sandbox": false, "attempt_number": 2, "http_status_code": 500, "duration_ms": 12, "payload": [], "response_body": "boom", "response_headers": null, "error_message": "HTTP 500", "delivered_at": null, "timestamp": "2026-10-01T00:00:00Z"});
    if let Some(value) = next_retry_at {
        delivery["next_retry_at"] = value;
    }
    delivery
}

#[tokio::test]
async fn deliveries_expose_the_next_automatic_retry() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        200,
        delivery_detail(Some(json!("2026-10-01T00:05:00Z"))),
    ));
    transport.reply(Reply::json(200, delivery_detail(Some(Value::Null))));
    transport.reply(Reply::json(200, delivery_detail(None)));
    let client = team_client(&transport);
    let deliveries = client.webhooks().deliveries();

    let scheduled = deliveries.retrieve("w1", "x1").await.unwrap();
    assert_eq!(
        scheduled.next_retry_at,
        Some(Some("2026-10-01T00:05:00Z".into()))
    );
    assert_eq!(target(&transport.last()), "/webhooks/w1/deliveries/x1");
    // null: no automatic retry is scheduled.
    let none = deliveries.retrieve("w1", "x1").await.unwrap();
    assert_eq!(none.next_retry_at, Some(None));
    let absent = deliveries.retrieve("w1", "x1").await.unwrap();
    assert_eq!(absent.next_retry_at, None);
}

#[tokio::test]
async fn retry_delivery_posts_without_a_body() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        202,
        json!({"message": "Webhook delivery retry queued.", "delivery_id": "x1"}),
    ));
    let retried = team_client(&transport)
        .webhooks()
        .deliveries()
        .retry("w1", "x1")
        .await
        .unwrap();
    assert_eq!(retried.message, "Webhook delivery retry queued.");
    assert_eq!(retried.delivery_id, "x1");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/webhooks/w1/deliveries/x1/retry");
    assert_eq!(
        header(&request, "authorization"),
        Some(format!("Bearer {TEAM_TOKEN}").as_str())
    );
    assert_eq!(header(&request, "x-lettermint-token"), None);
    assert_eq!(header(&request, "idempotency-key"), None);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);
}

#[tokio::test]
async fn retry_delivery_checks_its_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    for (webhook_id, delivery_id, name) in
        [("..", "x1", "`webhook_id`"), ("w1", "", "`delivery_id`")]
    {
        let error = client
            .webhooks()
            .deliveries()
            .retry(webhook_id, delivery_id)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{error:?}");
        assert!(error.to_string().contains(name), "{error}");
    }

    let error = sending_client(&transport)
        .webhooks()
        .deliveries()
        .retry("w1", "x1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

#[tokio::test]
async fn retry_delivery_conflicts_expose_the_code() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(
        409,
        json!({"error": {"code": "WEBHOOK_DELIVERY_NOT_RETRYABLE", "message": "This delivery cannot be retried."}}),
    ));
    let error = team_client(&transport)
        .webhooks()
        .deliveries()
        .retry("w1", "x1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(error.status(), Some(409));
    assert_eq!(error.code(), Some("WEBHOOK_DELIVERY_NOT_RETRYABLE"));
    assert_eq!(
        error.api_error().unwrap().message(),
        "This delivery cannot be retried."
    );
}

#[tokio::test]
async fn retry_delivery_rate_limits_accept_a_plain_message() {
    let transport = MockTransport::new();
    transport.reply(
        Reply::json(429, json!({"message": "Too Many Attempts."})).header("retry-after", "30"),
    );
    let error = team_client(&transport)
        .webhooks()
        .deliveries()
        .retry("w1", "x1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::RateLimit(_)), "{error:?}");
    assert_eq!(error.code(), None);
    assert_eq!(error.api_error().unwrap().message(), "Too Many Attempts.");
    assert_eq!(
        error.api_error().unwrap().retry_after(),
        Some(std::time::Duration::from_secs(30))
    );
}

fn invite(id: &str) -> Value {
    json!({"id": id, "email": format!("{id}@example.com"), "role": {"id": "r1", "name": "Developer"}, "project_access": {"scope": "selected", "projects": [{"id": "p1", "name": "Production"}]}, "created_at": "2026-10-01T00:00:00Z"})
}

fn assert_team_auth(request: &lettermint::HttpRequest) {
    assert_eq!(
        header(request, "authorization"),
        Some(format!("Bearer {TEAM_TOKEN}").as_str())
    );
    assert_eq!(header(request, "x-lettermint-token"), None);
    assert_eq!(header(request, "idempotency-key"), None);
}

#[tokio::test]
async fn invites_list_retrieve_and_iterate() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(page(json!([invite("i1")]), Some("c2")));
    let page_one = client
        .team()
        .invites()
        .list(&ListTeamInvitesQuery {
            page_size: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page_one.data[0].email, "i1@example.com");
    assert_eq!(page_one.data[0].role.name, "Developer");
    assert_eq!(
        page_one.data[0].project_access.scope,
        ProjectAccessScope::Selected
    );
    assert_eq!(page_one.data[0].project_access.projects[0].id, "p1");
    assert_eq!(page_one.next_cursor.as_deref(), Some("c2"));
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/team/invites?page%5Bsize%5D=1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    transport.reply(Reply::json(200, invite("i1")));
    let retrieved = client.team().invites().retrieve("i1").await.unwrap();
    assert_eq!(retrieved.id, "i1");
    assert_eq!(retrieved.created_at, "2026-10-01T00:00:00Z");
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/team/invites/i1");
    assert_team_auth(&request);

    transport.reply(page(json!([invite("i1"), invite("i2")]), Some("c2")));
    transport.reply(page(json!([invite("i3")]), None));
    let mut invites = client.team().invites().iterate(&ListTeamInvitesQuery {
        page_size: Some(2),
        ..Default::default()
    });
    let mut ids = Vec::new();
    while let Some(invite) = invites.next().await {
        ids.push(invite.unwrap().id);
    }
    assert_eq!(ids, ["i1", "i2", "i3"]);
    assert_eq!(
        target(&transport.last()),
        "/team/invites?page%5Bsize%5D=2&page%5Bcursor%5D=c2"
    );
}

#[tokio::test]
async fn invites_create_update_and_revoke() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(201, invite("i1")));
    let created = client
        .team()
        .invites()
        .create(&CreateTeamInviteData::new(
            "i1@example.com",
            "r1",
            CreateTeamInviteDataProjectAccess {
                scope: ProjectAccessScope::Selected,
                project_ids: Some(vec!["p1".into()]),
            },
        ))
        .await
        .unwrap();
    assert_eq!(created.id, "i1");
    assert_eq!(created.role.id, "r1");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/team/invites");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(
        body_json(&request),
        json!({"email": "i1@example.com", "role_id": "r1", "project_access": {"scope": "selected", "project_ids": ["p1"]}})
    );

    transport.reply(Reply::json(200, invite("i1")));
    let updated = client
        .team()
        .invites()
        .update(
            "i1",
            &UpdateTeamInviteData::new(
                "new@example.com",
                "r2",
                UpdateTeamInviteDataProjectAccess::new(ProjectAccessScope::All),
            ),
        )
        .await
        .unwrap();
    assert_eq!(updated.id, "i1");
    let request = transport.last();
    assert_eq!(request.method, http::Method::PUT);
    assert_eq!(target(&request), "/team/invites/i1");
    assert_team_auth(&request);
    // Without project ids, only the scope is sent.
    assert_eq!(
        body_json(&request),
        json!({"email": "new@example.com", "role_id": "r2", "project_access": {"scope": "all"}})
    );

    transport.reply(Reply::json(200, json!({"message": "Team invite revoked."})));
    let revoked = client.team().invites().revoke("i1").await.unwrap();
    assert_eq!(revoked.message, "Team invite revoked.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/team/invites/i1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn invite_errors_map_to_the_error_variants() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let body = || {
        CreateTeamInviteData::new(
            "i1@example.com",
            "r1",
            CreateTeamInviteDataProjectAccess::new(ProjectAccessScope::All),
        )
    };

    transport.reply(Reply::json(
        409,
        json!({"message": "The team has no free seat."}),
    ));
    let error = client.team().invites().create(&body()).await.unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(error.status(), Some(409));
    assert_eq!(
        error.api_error().unwrap().message(),
        "The team has no free seat."
    );

    transport.reply(Reply::json(
        422,
        json!({"message": "The email field must be a valid email address.", "errors": {"email": ["The email field must be a valid email address."]}}),
    ));
    let error = client.team().invites().create(&body()).await.unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    let errors = error.api_error().unwrap().errors().unwrap();
    assert_eq!(
        errors["email"],
        ["The email field must be a valid email address."]
    );
}

#[tokio::test]
async fn invites_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let invites = client.team().invites();
    let body = UpdateTeamInviteData::new(
        "i1@example.com",
        "r1",
        UpdateTeamInviteDataProjectAccess::new(ProjectAccessScope::All),
    );
    for id in ["", ".", ".."] {
        let errors = [
            invites.retrieve(id).await.unwrap_err(),
            invites.update(id, &body).await.unwrap_err(),
            invites.revoke(id).await.unwrap_err(),
        ];
        for error in errors {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`invite_id`"), "{error}");
        }
    }

    let error = sending_client(&transport)
        .team()
        .invites()
        .list(&Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

fn role(id: &str, description: Option<Value>) -> Value {
    let mut role = json!({"id": id, "name": "Developer", "system_key": null, "permissions": ["members:read"], "assignable": true});
    if let Some(value) = description {
        role["description"] = value;
    }
    role
}

#[tokio::test]
async fn roles_retrieve_with_and_without_a_description() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(200, role("r1", Some(json!("Builds things")))));
    transport.reply(Reply::json(200, role("r1", Some(Value::Null))));
    transport.reply(Reply::json(200, role("r1", None)));
    transport.reply(Reply::json(
        200,
        json!({"id": "r0", "name": "Owner", "description": null, "system_key": "owner", "permissions": [], "assignable": false}),
    ));
    let client = team_client(&transport);
    let team = client.team();

    let described = team.retrieve_role("r1").await.unwrap();
    assert_eq!(described.id, "r1");
    assert_eq!(described.description, Some(Some("Builds things".into())));
    assert_eq!(described.system_key, None);
    assert_eq!(described.permissions, [RbacPermission::MembersRead]);
    assert!(described.assignable);
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/team/roles/r1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    // null: the role has no description.
    let null = team.retrieve_role("r1").await.unwrap();
    assert_eq!(null.description, Some(None));
    let absent = team.retrieve_role("r1").await.unwrap();
    assert_eq!(absent.description, None);
    let owner = team.retrieve_role("r0").await.unwrap();
    assert_eq!(owner.system_key, Some(BuiltInTeamRole::Owner));
    assert!(!owner.assignable);
}

#[tokio::test]
async fn roles_create_update_and_duplicate_send_their_bodies() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let team = client.team();

    transport.reply(Reply::json(201, role("r2", Some(json!("Reads members")))));
    let created = team
        .create_role(&CreateTeamRoleData {
            name: "Developer".into(),
            description: Some(Some("Reads members".into())),
            permissions: vec![RbacPermission::MembersRead],
        })
        .await
        .unwrap();
    assert_eq!(created.id, "r2");
    assert_eq!(created.description, Some(Some("Reads members".into())));
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/team/roles");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(
        body_json(&request),
        json!({"name": "Developer", "description": "Reads members", "permissions": ["members:read"]})
    );

    // Without a description the key is left out.
    transport.reply(Reply::json(201, role("r3", Some(Value::Null))));
    team.create_role(&CreateTeamRoleData {
        name: "Viewer".into(),
        permissions: vec![RbacPermission::MembersRead],
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "Viewer", "permissions": ["members:read"]})
    );

    // Some(None) clears the description.
    transport.reply(Reply::json(200, role("r2", Some(Value::Null))));
    let updated = team
        .update_role(
            "r2",
            &UpdateTeamRoleData {
                name: "Developer".into(),
                description: Some(None),
                permissions: vec![RbacPermission::TeamManage, RbacPermission::MembersRead],
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.description, Some(None));
    let request = transport.last();
    assert_eq!(request.method, http::Method::PUT);
    assert_eq!(target(&request), "/team/roles/r2");
    assert_team_auth(&request);
    assert_eq!(
        body_json(&request),
        json!({"name": "Developer", "description": null, "permissions": ["team:manage", "members:read"]})
    );

    transport.reply(Reply::json(201, role("r4", Some(json!("Reads members")))));
    let copy = team
        .duplicate_role(
            "r2",
            &DuplicateTeamRoleData {
                name: "Developer (copy)".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(copy.id, "r4");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/team/roles/r2/duplicate");
    assert_team_auth(&request);
    assert_eq!(body_json(&request), json!({"name": "Developer (copy)"}));
}

#[tokio::test]
async fn delete_role_sends_the_replacement_role_only_when_set() {
    let transport = MockTransport::new();
    transport.always(Reply::json(200, json!({"message": "Team role deleted."})));
    let client = team_client(&transport);

    let deleted = client
        .team()
        .delete_role("r2", &Default::default())
        .await
        .unwrap();
    assert_eq!(deleted.message, "Team role deleted.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/team/roles/r2");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    client
        .team()
        .delete_role(
            "r2",
            &DeleteTeamRoleQuery {
                replacement_role_id: Some("r1".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        target(&transport.last()),
        "/team/roles/r2?replacement_role_id=r1"
    );
}

#[tokio::test]
async fn role_conflicts_and_validation_errors() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        409,
        json!({"message": "The role is still assigned. Choose a replacement role."}),
    ));
    let error = client
        .team()
        .delete_role("r2", &Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(error.status(), Some(409));
    assert_eq!(
        error.api_error().unwrap().message(),
        "The role is still assigned. Choose a replacement role."
    );

    transport.reply(Reply::json(
        422,
        json!({"message": "The name has already been taken.", "errors": {"name": ["The name has already been taken."]}}),
    ));
    let error = client
        .team()
        .create_role(&CreateTeamRoleData {
            name: "Developer".into(),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["name"],
        ["The name has already been taken."]
    );
}

#[tokio::test]
async fn roles_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let team = client.team();
    for id in ["", ".", ".."] {
        let errors = [
            team.retrieve_role(id).await.unwrap_err(),
            team.update_role(id, &Default::default()).await.unwrap_err(),
            team.delete_role(id, &Default::default()).await.unwrap_err(),
            team.duplicate_role(id, &Default::default())
                .await
                .unwrap_err(),
        ];
        for error in errors {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`role_id`"), "{error}");
        }
    }

    let error = sending_client(&transport)
        .team()
        .create_role(&Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

#[tokio::test]
async fn members_list_filters_by_project() {
    let member = json!({"id": "u1", "name": "Jane", "email": "jane@example.com", "role": {"id": "r1", "name": "Developer", "system_key": null}, "project_access": {"scope": "all", "projects": []}, "joined_at": "2026-10-01T00:00:00Z"});
    let transport = MockTransport::new();
    transport.reply(page(json!([member]), None));
    transport.reply(page(json!([]), None));
    let client = team_client(&transport);

    let members = client
        .team()
        .members()
        .list(&ListTeamMembersQuery {
            filter_project_id: Some("p1".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(members.data[0].id, "u1");
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/team/members?filter%5Bproject_id%5D=p1");
    assert_team_auth(&request);

    // The iterator keeps the filter on every page; an unknown project is an empty list.
    let mut iterate = client.team().members().iterate(&ListTeamMembersQuery {
        page_size: Some(10),
        filter_project_id: Some("unknown".into()),
        ..Default::default()
    });
    assert!(iterate.next().await.is_none());
    assert_eq!(
        target(&transport.last()),
        "/team/members?page%5Bsize%5D=10&filter%5Bproject_id%5D=unknown"
    );
}

#[tokio::test]
async fn members_remove_deletes_the_member() {
    let transport = MockTransport::new();
    transport.reply(Reply::json(200, json!({"message": "Team member removed."})));
    let client = team_client(&transport);
    let removed = client.team().members().remove("u1").await.unwrap();
    assert_eq!(removed.message, "Team member removed.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/team/members/u1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);

    transport.reply(Reply::json(
        409,
        json!({"message": "The team owner cannot be removed."}),
    ));
    let error = client.team().members().remove("u0").await.unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(error.status(), Some(409));
    assert_eq!(
        error.api_error().unwrap().message(),
        "The team owner cannot be removed."
    );

    transport.reply(Reply::json(404, json!({"message": "Not found."})));
    let error = client.team().members().remove("u9").await.unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");

    let before = transport.count();
    for id in ["", ".", ".."] {
        let error = client.team().members().remove(id).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`user_id`"), "{error}");
    }
    let error = sending_client(&transport)
        .team()
        .members()
        .remove("u1")
        .await
        .unwrap_err();
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), before);
}

#[tokio::test]
async fn iterate_is_a_stream_and_ends_after_an_error() {
    let transport = MockTransport::new();
    transport.reply(page(json!([domain("d1")]), Some("c2")));
    transport.reply(Reply::json(500, json!({"message": "boom"})));
    let client = team_client(&transport);
    let mut stream = client.domains().iterate(&Default::default());
    let mut results = Vec::new();
    while let Some(item) =
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut stream).poll_next(cx)).await
    {
        results.push(item.map(|domain| domain.id));
    }
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].as_deref().unwrap(), "d1");
    assert!(matches!(results[1], Err(Error::Server(_))));
    assert_eq!(transport.count(), 2);
}

#[tokio::test]
async fn iterate_reports_config_errors_on_first_use() {
    let transport = MockTransport::new();
    let client = sending_client(&transport);
    let mut routes = client.routes().iterate("..", &Default::default());
    assert!(matches!(routes.next().await, Some(Err(Error::Config(_)))));
    assert!(routes.next().await.is_none());
    assert_eq!(transport.count(), 0);
}

fn project_api_token(id: &str) -> Value {
    json!({"id": id, "project_id": "p1", "name": "Production server", "short_token": false, "created_via": "api", "allowed_ips": [], "last_used_at": null, "created_at": "2026-10-28T09:00:00Z"})
}

#[tokio::test]
async fn project_api_tokens_list_and_iterate() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut legacy = project_api_token("t0");
    legacy["created_via"] = Value::Null;
    legacy["allowed_ips"] = json!(["203.0.113.0/24"]);
    legacy["last_used_at"] = json!("2026-10-28T10:00:00Z");

    transport.reply(page(json!([project_api_token("t1"), legacy]), Some("c2")));
    let page_one = client
        .projects()
        .api_tokens()
        .list(
            "p1",
            &ListProjectApiTokensQuery {
                page_size: Some(2),
                sort: Some(vec![ListProjectApiTokensQuerySortItem::CreatedAtDesc]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(page_one.data[0].id, "t1");
    assert_eq!(page_one.data[0].project_id, "p1");
    assert_eq!(page_one.data[0].name, "Production server");
    assert!(!page_one.data[0].short_token);
    assert_eq!(page_one.data[0].created_via, Some(ApiTokenSource::Api));
    assert_eq!(page_one.data[0].last_used_at, None);
    assert_eq!(page_one.data[1].created_via, None);
    assert_eq!(page_one.data[1].allowed_ips, ["203.0.113.0/24"]);
    assert_eq!(
        page_one.data[1].last_used_at.as_deref(),
        Some("2026-10-28T10:00:00Z")
    );
    assert_eq!(page_one.next_cursor.as_deref(), Some("c2"));
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(
        target(&request),
        "/projects/p1/api-tokens?page%5Bsize%5D=2&sort=-created_at"
    );
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    transport.reply(page(json!([project_api_token("t1")]), Some("c2")));
    transport.reply(page(json!([project_api_token("t2")]), None));
    let mut tokens = client
        .projects()
        .api_tokens()
        .iterate("p 1", &Default::default());
    let mut ids = Vec::new();
    while let Some(token) = tokens.next().await {
        ids.push(token.unwrap().id);
    }
    assert_eq!(ids, ["t1", "t2"]);
    assert_eq!(
        target(&transport.last()),
        "/projects/p%201/api-tokens?page%5Bcursor%5D=c2"
    );
}

#[tokio::test]
async fn project_api_tokens_create_and_delete() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut secret = project_api_token("t1");
    secret["token"] = json!("lm_ProjectTokenValue");

    transport.reply(Reply::json(
        201,
        json!({"data": secret, "smtp": {"host": "smtp.lettermint.co", "ports": [465, 587], "username": "lettermint"}, "message": "API token created."}),
    ));
    let created = client
        .projects()
        .api_tokens()
        .create(
            "p1",
            &StoreProjectApiTokenData {
                name: "Production server".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(created.data.id, "t1");
    assert_eq!(created.data.token, "lm_ProjectTokenValue");
    assert_eq!(created.data.created_via, Some(ApiTokenSource::Api));
    assert_eq!(created.message, "API token created.");
    let smtp = created.smtp.unwrap();
    assert_eq!(smtp.host, "smtp.lettermint.co");
    assert_eq!(smtp.ports, [465, 587]);
    assert_eq!(smtp.username, "lettermint");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/projects/p1/api-tokens");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    // Without short_token the key is left out.
    assert_eq!(body_json(&request), json!({"name": "Production server"}));

    // Without SMTP for the project, smtp is null.
    secret["short_token"] = json!(true);
    transport.reply(Reply::json(
        201,
        json!({"data": secret, "smtp": null, "message": "API token created."}),
    ));
    let created = client
        .projects()
        .api_tokens()
        .create(
            "p1",
            &StoreProjectApiTokenData {
                name: "Printer".into(),
                short_token: Some(true),
            },
        )
        .await
        .unwrap();
    assert!(created.data.short_token);
    assert_eq!(created.smtp, None);
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "Printer", "short_token": true})
    );

    transport.reply(Reply::json(200, json!({"message": "API token deleted."})));
    let deleted = client
        .projects()
        .api_tokens()
        .delete("p1", "t/1")
        .await
        .unwrap();
    assert_eq!(deleted.message, "API token deleted.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/projects/p1/api-tokens/t%2F1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn project_api_token_errors_map_to_the_error_variants() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        422,
        json!({"message": "The name field is required.", "errors": {"name": ["The name field is required."]}}),
    ));
    let error = client
        .projects()
        .api_tokens()
        .create("p1", &Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["name"],
        ["The name field is required."]
    );

    transport.reply(Reply::json(404, json!({"message": "Not found."})));
    let error = client
        .projects()
        .api_tokens()
        .delete("p1", "t9")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
    assert_eq!(error.status(), Some(404));
}

#[tokio::test]
async fn project_api_tokens_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let tokens = client.projects().api_tokens();
    for id in ["", ".", ".."] {
        let errors = [
            tokens.list(id, &Default::default()).await.unwrap_err(),
            tokens.create(id, &Default::default()).await.unwrap_err(),
            tokens.delete(id, "t1").await.unwrap_err(),
        ];
        for error in errors {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`project_id`"), "{error}");
        }
        let error = tokens.delete("p1", id).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`token_id`"), "{error}");
    }

    let error = sending_client(&transport)
        .projects()
        .api_tokens()
        .create("p1", &Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

fn team_api_token(id: &str) -> Value {
    json!({"id": id, "name": "Deploy", "abilities": ["read:domains", "write:projects"], "allowed_ips": ["203.0.113.0/24"], "created_via": "api", "expires_at": "2026-12-31T23:59:59Z", "last_used_at": null, "created_at": "2026-10-28T09:00:00Z"})
}

#[tokio::test]
async fn team_api_tokens_list_and_iterate() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut legacy = team_api_token("t0");
    legacy["abilities"] = json!(["*"]);
    legacy["allowed_ips"] = json!([]);
    legacy["created_via"] = Value::Null;
    legacy["expires_at"] = Value::Null;

    transport.reply(page(json!([team_api_token("t1"), legacy]), Some("c2")));
    let page_one = client
        .team()
        .api_tokens()
        .list(&ListTeamApiTokensQuery {
            page_size: Some(2),
            sort: Some(vec![ListTeamApiTokensQuerySortItem::Name]),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(page_one.data[0].id, "t1");
    assert_eq!(page_one.data[0].name, "Deploy");
    assert_eq!(
        page_one.data[0].abilities,
        ["read:domains", "write:projects"]
    );
    assert_eq!(page_one.data[0].allowed_ips, ["203.0.113.0/24"]);
    assert_eq!(page_one.data[0].created_via, Some(ApiTokenSource::Api));
    assert_eq!(
        page_one.data[0].expires_at.as_deref(),
        Some("2026-12-31T23:59:59Z")
    );
    assert_eq!(page_one.data[0].last_used_at, None);
    assert_eq!(page_one.data[1].abilities, ["*"]);
    assert_eq!(page_one.data[1].created_via, None);
    assert_eq!(page_one.data[1].expires_at, None);
    assert_eq!(page_one.next_cursor.as_deref(), Some("c2"));
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(
        target(&request),
        "/team/api-tokens?page%5Bsize%5D=2&sort=name"
    );
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    transport.reply(page(json!([team_api_token("t1")]), Some("c2")));
    transport.reply(page(json!([team_api_token("t2")]), None));
    let mut tokens = client.team().api_tokens().iterate(&Default::default());
    let mut ids = Vec::new();
    while let Some(token) = tokens.next().await {
        ids.push(token.unwrap().id);
    }
    assert_eq!(ids, ["t1", "t2"]);
    assert_eq!(
        target(&transport.last()),
        "/team/api-tokens?page%5Bcursor%5D=c2"
    );
}

#[tokio::test]
async fn team_api_tokens_create_and_delete() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut secret = team_api_token("t1");
    secret["token"] = json!("lm_team_NewTokenValue");
    transport.always(Reply::json(
        201,
        json!({"data": secret, "message": "API token created."}),
    ));

    let created = client
        .team()
        .api_tokens()
        .create(&StoreTeamApiTokenData {
            name: "Deploy".into(),
            abilities: vec!["read:domains".into(), "write:projects".into()],
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(created.data.id, "t1");
    assert_eq!(created.data.token, "lm_team_NewTokenValue");
    assert_eq!(created.data.abilities, ["read:domains", "write:projects"]);
    assert_eq!(created.data.allowed_ips, ["203.0.113.0/24"]);
    assert_eq!(
        created.data.expires_at.as_deref(),
        Some("2026-12-31T23:59:59Z")
    );
    assert_eq!(created.message, "API token created.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/team/api-tokens");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    // Without expires_at the key is left out.
    assert_eq!(
        body_json(&request),
        json!({"name": "Deploy", "abilities": ["read:domains", "write:projects"]})
    );

    client
        .team()
        .api_tokens()
        .create(&StoreTeamApiTokenData {
            name: "CI".into(),
            abilities: vec!["read:domains".into()],
            expires_at: Some(Some("2026-11-30T00:00:00Z".into())),
        })
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "CI", "abilities": ["read:domains"], "expires_at": "2026-11-30T00:00:00Z"})
    );

    // Some(None) sends null.
    client
        .team()
        .api_tokens()
        .create(&StoreTeamApiTokenData {
            name: "CI".into(),
            abilities: vec![],
            expires_at: Some(None),
        })
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "CI", "abilities": [], "expires_at": null})
    );

    let transport = MockTransport::new();
    let client = team_client(&transport);
    transport.reply(Reply::json(200, json!({"message": "API token deleted."})));
    let deleted = client.team().api_tokens().delete("t/1").await.unwrap();
    assert_eq!(deleted.message, "API token deleted.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/team/api-tokens/t%2F1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn team_api_tokens_update_sends_only_the_set_fields() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut renamed = team_api_token("t1");
    renamed["name"] = json!("Deploy (production)");
    renamed["abilities"] = json!(["read:domains"]);
    transport.always(Reply::json(200, renamed));

    let updated = client
        .team()
        .api_tokens()
        .update(
            "t/1",
            &UpdateTeamApiTokenData {
                name: Some("Deploy (production)".into()),
                abilities: Some(vec!["read:domains".into()]),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.id, "t1");
    assert_eq!(updated.name, "Deploy (production)");
    assert_eq!(updated.abilities, ["read:domains"]);
    assert_eq!(updated.allowed_ips, ["203.0.113.0/24"]);
    assert_eq!(updated.created_via, Some(ApiTokenSource::Api));
    assert_eq!(updated.expires_at.as_deref(), Some("2026-12-31T23:59:59Z"));
    let request = transport.last();
    assert_eq!(request.method, http::Method::PUT);
    assert_eq!(target(&request), "/team/api-tokens/t%2F1");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(
        body_json(&request),
        json!({"name": "Deploy (production)", "abilities": ["read:domains"]})
    );

    // Unset fields are left out, so they stay unchanged.
    client
        .team()
        .api_tokens()
        .update(
            "t1",
            &UpdateTeamApiTokenData {
                name: Some("CI".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({"name": "CI"}));

    client
        .team()
        .api_tokens()
        .update(
            "t1",
            &UpdateTeamApiTokenData {
                abilities: Some(vec![]),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({"abilities": []}));

    // An empty body changes nothing.
    client
        .team()
        .api_tokens()
        .update("t1", &Default::default())
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({}));
}

#[tokio::test]
async fn team_api_token_errors_map_to_the_error_variants() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        422,
        json!({"message": "The abilities field is required.", "errors": {"abilities": ["The abilities field is required."]}}),
    ));
    let error = client
        .team()
        .api_tokens()
        .create(&StoreTeamApiTokenData {
            name: "Deploy".into(),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["abilities"],
        ["The abilities field is required."]
    );

    transport.reply(Reply::json(
        403,
        json!({"message": "This action is unauthorized."}),
    ));
    let error = client.team().api_tokens().delete("t1").await.unwrap_err();
    assert!(matches!(error, Error::Permission(_)), "{error:?}");
    assert_eq!(error.status(), Some(403));

    transport.reply(Reply::json(
        403,
        json!({"error": {"code": "ABILITY_NOT_HELD", "message": "The token does not have the abilities it grants."}}),
    ));
    let error = client
        .team()
        .api_tokens()
        .update(
            "t1",
            &UpdateTeamApiTokenData {
                abilities: Some(vec!["write:team".into()]),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Permission(_)), "{error:?}");
    assert_eq!(error.code(), Some("ABILITY_NOT_HELD"));

    transport.reply(Reply::json(
        422,
        json!({"message": "The name field must be a string.", "errors": {"name": ["The name field must be a string."]}}),
    ));
    let error = client
        .team()
        .api_tokens()
        .update("t1", &Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["name"],
        ["The name field must be a string."]
    );

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client
        .team()
        .api_tokens()
        .update("missing", &Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
}

#[tokio::test]
async fn team_api_tokens_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    for id in ["", ".", ".."] {
        let error = client.team().api_tokens().delete(id).await.unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`token_id`"), "{error}");
        let error = client
            .team()
            .api_tokens()
            .update(id, &Default::default())
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
        assert!(error.to_string().contains("`token_id`"), "{error}");
    }

    let error = sending_client(&transport)
        .team()
        .api_tokens()
        .create(&Default::default())
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

fn tracking_domain(domain: Option<&str>, verified: bool) -> Value {
    json!({"domain": domain, "verified": verified, "active": verified, "verified_at": if verified { json!("2026-11-20T10:00:00Z") } else { Value::Null }, "last_verification_at": null, "cname_target": "track.lettermint.test"})
}

#[tokio::test]
async fn tracking_domain_retrieve_update_and_delete() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(200, tracking_domain(None, false)));
    let current = client
        .projects()
        .tracking_domain()
        .retrieve("p/1")
        .await
        .unwrap();
    assert_eq!(current.domain, None);
    assert!(!current.verified);
    assert!(!current.active);
    assert_eq!(current.verified_at, None);
    assert_eq!(current.cname_target, "track.lettermint.test");
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/projects/p%2F1/tracking-domain");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    transport.reply(Reply::json(
        200,
        json!({"data": tracking_domain(Some("track.acme.com"), false), "message": "Tracking domain updated."}),
    ));
    let updated = client
        .projects()
        .tracking_domain()
        .update(
            "p1",
            &UpdateProjectTrackingDomainData {
                domain: "track.acme.com".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.message, "Tracking domain updated.");
    assert_eq!(updated.data.domain.as_deref(), Some("track.acme.com"));
    assert!(!updated.data.verified);
    let request = transport.last();
    assert_eq!(request.method, http::Method::PUT);
    assert_eq!(target(&request), "/projects/p1/tracking-domain");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(body_json(&request), json!({"domain": "track.acme.com"}));

    transport.reply(Reply::empty(204));
    client
        .projects()
        .tracking_domain()
        .delete("p1")
        .await
        .unwrap();
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/projects/p1/tracking-domain");
    assert_team_auth(&request);
    assert_eq!(request.body, None);

    // Get project includes the tracking domain.
    transport.reply(Reply::json(
        200,
        json!({"id": "p1", "name": "Production", "delivery_mode": "live", "smtp_enabled": false, "redact_email_content": false, "default_route_id": null, "token_generated_at": null, "token_last_used_at": null, "token_last_used_ip": null, "created_at": "2026-10-01T00:00:00Z", "updated_at": "2026-10-01T00:00:00Z", "tracking_domain": tracking_domain(Some("track.acme.com"), true)}),
    ));
    let project = client
        .projects()
        .retrieve("p1", &Default::default())
        .await
        .unwrap();
    let domain = project.tracking_domain.unwrap();
    assert_eq!(domain.domain.as_deref(), Some("track.acme.com"));
    assert!(domain.verified);
    assert!(domain.active);
    assert_eq!(domain.verified_at.as_deref(), Some("2026-11-20T10:00:00Z"));
}

#[tokio::test]
async fn tracking_domain_verify_decodes_both_outcomes() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        200,
        json!({"data": {"domain": "track.acme.com", "verified": true, "verified_at": "2026-11-20T10:00:00Z", "expected_cname": "track.lettermint.test", "found_cname": "track.lettermint.test", "temporary_error": false}, "message": "Tracking domain verified."}),
    ));
    let verified = client
        .projects()
        .tracking_domain()
        .verify("p1")
        .await
        .unwrap();
    assert!(verified.data.verified);
    assert_eq!(
        verified.data.found_cname.as_deref(),
        Some("track.lettermint.test")
    );
    assert_eq!(verified.message, "Tracking domain verified.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/projects/p1/tracking-domain/verify");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
    assert_eq!(header(&request, "content-type"), None);

    // A failed check is a 422 with the same shape.
    transport.reply(Reply::json(
        422,
        json!({"data": {"domain": "track.acme.com", "verified": false, "verified_at": null, "expected_cname": "track.lettermint.test", "found_cname": null, "temporary_error": true}, "message": "The DNS lookup failed. Try again later."}),
    ));
    let error = client
        .projects()
        .tracking_domain()
        .verify("p1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(error.status(), Some(422));
    let body = error.api_error().unwrap().body().unwrap().clone();
    let result: ProjectTrackingDomainVerificationResponse = serde_json::from_value(body).unwrap();
    assert!(!result.data.verified);
    assert!(result.data.temporary_error);
    assert_eq!(result.data.found_cname, None);
    assert_eq!(result.data.expected_cname, "track.lettermint.test");
    assert_eq!(result.message, "The DNS lookup failed. Try again later.");
}

#[tokio::test]
async fn tracking_domain_errors_map_to_the_error_variants() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        422,
        json!({"message": "The domain has already been taken.", "errors": {"domain": ["The domain has already been taken."]}}),
    ));
    let error = client
        .projects()
        .tracking_domain()
        .update(
            "p1",
            &UpdateProjectTrackingDomainData {
                domain: "track.acme.com".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["domain"],
        ["The domain has already been taken."]
    );

    transport.reply(Reply::json(
        403,
        json!({"message": "Your plan does not include custom tracking domains."}),
    ));
    let error = client
        .projects()
        .tracking_domain()
        .update(
            "p1",
            &UpdateProjectTrackingDomainData {
                domain: "track.acme.com".into(),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Permission(_)), "{error:?}");

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client
        .projects()
        .tracking_domain()
        .retrieve("missing")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
}

#[tokio::test]
async fn tracking_domain_checks_its_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    for id in ["", ".", ".."] {
        let tracking = client.projects().tracking_domain();
        let errors = [
            tracking.retrieve(id).await.map(|_| ()).unwrap_err(),
            tracking
                .update(id, &Default::default())
                .await
                .map(|_| ())
                .unwrap_err(),
            tracking.delete(id).await.unwrap_err(),
            tracking.verify(id).await.map(|_| ()).unwrap_err(),
        ];
        for error in errors {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`project_id`"), "{error}");
        }
    }

    let error = sending_client(&transport)
        .projects()
        .tracking_domain()
        .retrieve("p1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}

fn route(extra: Value) -> Value {
    let mut value = json!({"id": "r1", "project_id": "p1", "slug": "in", "name": "In", "route_type": "inbound", "is_default": false, "created_at": "2026-10-01T00:00:00Z", "updated_at": "2026-10-01T00:00:00Z"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    value
}

#[tokio::test]
async fn routes_send_the_malware_quarantine_and_unmatched_action() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    transport.always(Reply::json(
        200,
        json!({"data": route(json!({"inbound_quarantine_malware": false, "inbound_unmatched_action": "reject"})), "message": "Route saved."}),
    ));

    let created = client
        .routes()
        .create(
            "p1",
            &StoreRouteData {
                inbound_quarantine_malware: Some(Some(false)),
                inbound_unmatched_action: Some(Some(InboundUnmatchedAction::Reject)),
                ..StoreRouteData::new("Support", RouteType::Inbound)
            },
        )
        .await
        .unwrap();
    assert_eq!(created.data.inbound_quarantine_malware, Some(false));
    assert_eq!(
        created.data.inbound_unmatched_action,
        Some(InboundUnmatchedAction::Reject)
    );
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/projects/p1/routes");
    assert_team_auth(&request);
    assert_eq!(
        body_json(&request),
        json!({"name": "Support", "route_type": "inbound", "inbound_quarantine_malware": false, "inbound_unmatched_action": "reject"})
    );

    // Without the new fields, the keys are left out.
    client
        .routes()
        .create("p1", &StoreRouteData::new("Support", RouteType::Inbound))
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"name": "Support", "route_type": "inbound"})
    );

    client
        .routes()
        .update(
            "r1",
            &UpdateRouteData {
                inbound_quarantine_malware: Some(Some(true)),
                inbound_unmatched_action: Some(Some(InboundUnmatchedAction::Quarantine)),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let request = transport.last();
    assert_eq!(request.method, http::Method::PUT);
    assert_eq!(target(&request), "/routes/r1");
    assert_eq!(
        body_json(&request),
        json!({"inbound_quarantine_malware": true, "inbound_unmatched_action": "quarantine"})
    );

    // The same settings in the inbound settings object, and null to reset them.
    client
        .routes()
        .update(
            "r1",
            &UpdateRouteData {
                inbound_settings: Some(Some(UpdateRouteInboundSettingsData {
                    inbound_quarantine_malware: Some(Some(false)),
                    inbound_unmatched_action: Some(Some(InboundUnmatchedAction::SpamFilter)),
                    ..Default::default()
                })),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"inbound_settings": {"inbound_quarantine_malware": false, "inbound_unmatched_action": "spam_filter"}})
    );
    client
        .routes()
        .update(
            "r1",
            &UpdateRouteData {
                inbound_unmatched_action: Some(None),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"inbound_unmatched_action": null})
    );

    // A route from an API version without the fields decodes them as None.
    transport.always(Reply::json(200, route(json!({}))));
    let route = client
        .routes()
        .retrieve("r1", &Default::default())
        .await
        .unwrap();
    assert_eq!(route.inbound_quarantine_malware, None);
    assert_eq!(route.inbound_unmatched_action, None);
}

fn inbound_message(extra: Value) -> Value {
    let mut value = json!({"id": "m1", "type": "inbound", "status": "quarantined", "delivery_mode": "live", "sandbox_result": null, "status_changed_at": null, "scheduled_at": null, "tag": null, "tags": [], "from_email": "sender@example.com", "from_name": null, "reply_to": null, "subject": "Invoice", "to": [{"email": "support@acme.com", "name": null, "sandbox_result": null}], "cc": null, "bcc": null, "attachments": null, "metadata": null, "route_id": "r1", "created_at": "2026-12-01T10:00:00Z"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    value
}

#[tokio::test]
async fn messages_expose_detected_malware() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        200,
        inbound_message(
            json!({"malware": {"signatures": ["Win.Trojan.Agent-123", "Eicar-Signature"], "detections": [{"signature": "Win.Trojan.Agent-123", "kind": "trojan", "platform": "win", "family": "Agent"}, {"signature": "Eicar-Signature", "kind": "other", "platform": null, "family": null}]}}),
        ),
    ));
    let message = client.messages().retrieve("m1").await.unwrap();
    assert_eq!(message.status, MessageStatus::Quarantined);
    let malware = message.malware.unwrap();
    assert_eq!(
        malware.signatures,
        ["Win.Trojan.Agent-123", "Eicar-Signature"]
    );
    assert_eq!(malware.detections[0].kind, InboundMalwareKind::Trojan);
    assert_eq!(malware.detections[0].platform.as_deref(), Some("win"));
    assert_eq!(malware.detections[0].family.as_deref(), Some("Agent"));
    assert_eq!(malware.detections[1].kind, InboundMalwareKind::OtherKind);
    assert_eq!(malware.detections[1].kind.as_str(), "other");
    assert_eq!(malware.detections[1].platform, None);
    assert_eq!(malware.detections[1].family, None);

    // A message without malware has no key.
    transport.reply(Reply::json(200, inbound_message(json!({}))));
    let message = client.messages().retrieve("m1").await.unwrap();
    assert_eq!(message.malware, None);

    transport.reply(Reply::json(
        200,
        json!({"data": [{"message_id": "m1", "event": "inbound_malware_detected", "tag": null, "tags": [], "metadata": {"signatures": ["Win.Trojan.Agent-123"]}, "timestamp": "2026-12-01T10:00:01Z"}], "path": null, "per_page": 30, "next_cursor": null, "next_page_url": null, "prev_cursor": null, "prev_page_url": null}),
    ));
    let events = client
        .messages()
        .events("m1", &Default::default())
        .await
        .unwrap();
    assert_eq!(
        events.data[0].event,
        MessageEventType::InboundMalwareDetected
    );
}

#[tokio::test]
async fn stats_expose_the_complaint_rate() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let stats = |complaint_rate: Option<Value>| {
        let mut totals = json!({"sent": 1000, "delivered": 990, "hard_bounced": 10, "spam_complaints": 2, "opened": null, "clicked": null, "inbound": {"received": 0}, "transactional": null, "broadcast": null, "effective_opened": null, "machine_opened": null, "machine_clicked": null});
        if let Some(rate) = complaint_rate {
            totals["complaint_rate"] = rate;
        }
        Reply::json(
            200,
            json!({"from": "2026-11-01", "to": "2026-11-30", "totals": totals, "daily": []}),
        )
    };
    let query = GetStatsQuery {
        from: "2026-11-01".into(),
        to: "2026-11-30".into(),
        ..Default::default()
    };

    transport.reply(stats(Some(json!(0.002))));
    let data = client.stats().retrieve(&query).await.unwrap();
    assert_eq!(data.totals.complaint_rate, Some(Some(0.002)));

    transport.reply(stats(Some(Value::Null)));
    let data = client.stats().retrieve(&query).await.unwrap();
    assert_eq!(data.totals.complaint_rate, Some(None));

    transport.reply(stats(None));
    let data = client.stats().retrieve(&query).await.unwrap();
    assert_eq!(data.totals.complaint_rate, None);
}

fn inbound_rule(id: &str, position: i64, action: &str) -> Value {
    json!({"id": id, "position": position, "action": action, "senders": [{"type": "domain", "value": "partner.example"}, {"type": "email", "value": "ceo@client.example"}], "last_matched_at": null, "created_at": "2026-12-01T10:00:00Z"})
}

#[tokio::test]
async fn inbound_rules_list() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let mut matched = inbound_rule("ir2", 2, "reject");
    matched["last_matched_at"] = json!("2026-12-02T08:00:00Z");
    transport.reply(Reply::json(
        200,
        json!({"data": [inbound_rule("ir1", 1, "allow"), matched]}),
    ));

    let rules = client.routes().inbound_rules().list("r/1").await.unwrap();
    assert_eq!(rules.data.len(), 2);
    let first = &rules.data[0];
    assert_eq!(first.id, "ir1");
    assert_eq!(first.position, 1);
    assert_eq!(first.action, InboundRuleAction::Allow);
    assert_eq!(first.senders[0].r#type, InboundSenderType::Domain);
    assert_eq!(first.senders[0].value, "partner.example");
    assert_eq!(first.senders[1].r#type, InboundSenderType::Email);
    assert_eq!(first.senders[1].value, "ceo@client.example");
    assert_eq!(first.last_matched_at, None);
    assert_eq!(rules.data[1].action, InboundRuleAction::Reject);
    assert_eq!(
        rules.data[1].last_matched_at.as_deref(),
        Some("2026-12-02T08:00:00Z")
    );
    let request = transport.last();
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(target(&request), "/routes/r%2F1/inbound-rules");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn inbound_rules_create_update_and_delete() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        201,
        json!({"data": inbound_rule("ir1", 3, "quarantine"), "message": "Inbound rule created."}),
    ));
    let created = client
        .routes()
        .inbound_rules()
        .create(
            "r1",
            &CreateInboundRuleRequest::new(
                InboundRuleAction::Quarantine,
                vec!["partner.example".into(), "ceo@client.example".into()],
            ),
        )
        .await
        .unwrap();
    assert_eq!(created.message, "Inbound rule created.");
    assert_eq!(created.data.id, "ir1");
    assert_eq!(created.data.position, 3);
    assert_eq!(created.data.action, InboundRuleAction::Quarantine);
    let request = transport.last();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(target(&request), "/routes/r1/inbound-rules");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    // Without a position the key is left out.
    assert_eq!(
        body_json(&request),
        json!({"action": "quarantine", "senders": ["partner.example", "ceo@client.example"]})
    );

    transport.reply(Reply::json(
        201,
        json!({"data": inbound_rule("ir2", 1, "allow"), "message": "Inbound rule created."}),
    ));
    client
        .routes()
        .inbound_rules()
        .create(
            "r1",
            &CreateInboundRuleRequest {
                position: Some(1),
                ..CreateInboundRuleRequest::new(
                    InboundRuleAction::Allow,
                    vec!["partner.example".into()],
                )
            },
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(&transport.last()),
        json!({"action": "allow", "senders": ["partner.example"], "position": 1})
    );

    transport.always(Reply::json(
        200,
        json!({"data": inbound_rule("ir1", 2, "reject"), "message": "Inbound rule updated."}),
    ));
    let updated = client
        .routes()
        .inbound_rules()
        .update(
            "r1",
            "ir/1",
            &UpdateInboundRuleRequest {
                action: Some(InboundRuleAction::Reject),
                senders: Some(vec!["spam.example".into()]),
                position: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.message, "Inbound rule updated.");
    assert_eq!(updated.data.action, InboundRuleAction::Reject);
    assert_eq!(updated.data.position, 2);
    let request = transport.last();
    assert_eq!(request.method, http::Method::PATCH);
    assert_eq!(target(&request), "/routes/r1/inbound-rules/ir%2F1");
    assert_team_auth(&request);
    assert_eq!(header(&request, "content-type"), Some("application/json"));
    assert_eq!(
        body_json(&request),
        json!({"action": "reject", "senders": ["spam.example"], "position": 2})
    );

    // Only the set fields are sent.
    client
        .routes()
        .inbound_rules()
        .update(
            "r1",
            "ir1",
            &UpdateInboundRuleRequest {
                position: Some(1),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({"position": 1}));
    client
        .routes()
        .inbound_rules()
        .update("r1", "ir1", &Default::default())
        .await
        .unwrap();
    assert_eq!(body_json(&transport.last()), json!({}));

    let transport = MockTransport::new();
    let client = team_client(&transport);
    transport.reply(Reply::json(
        200,
        json!({"message": "Inbound rule deleted."}),
    ));
    let deleted = client
        .routes()
        .inbound_rules()
        .delete("r1", "ir1")
        .await
        .unwrap();
    assert_eq!(deleted.message, "Inbound rule deleted.");
    let request = transport.last();
    assert_eq!(request.method, http::Method::DELETE);
    assert_eq!(target(&request), "/routes/r1/inbound-rules/ir1");
    assert_team_auth(&request);
    assert_eq!(request.body, None);
}

#[tokio::test]
async fn inbound_rule_errors_map_to_the_error_variants() {
    let transport = MockTransport::new();
    let client = team_client(&transport);

    transport.reply(Reply::json(
        422,
        json!({"message": "partner.example is already in another allow rule.", "errors": {"senders.0": ["partner.example is already in another allow rule."]}}),
    ));
    let error = client
        .routes()
        .inbound_rules()
        .create(
            "r1",
            &CreateInboundRuleRequest::new(
                InboundRuleAction::Allow,
                vec!["partner.example".into()],
            ),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");
    assert_eq!(
        error.api_error().unwrap().errors().unwrap()["senders.0"],
        ["partner.example is already in another allow rule."]
    );

    transport.reply(Reply::json(
        422,
        json!({"message": "The position field must be at least 1.", "errors": {"position": ["The position field must be at least 1."]}}),
    ));
    let error = client
        .routes()
        .inbound_rules()
        .update(
            "r1",
            "ir1",
            &UpdateInboundRuleRequest {
                position: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Validation(_)), "{error:?}");

    transport.reply(Reply::json(
        404,
        json!({"error": {"code": "RESOURCE_NOT_FOUND", "message": "Not found."}}),
    ));
    let error = client
        .routes()
        .inbound_rules()
        .delete("r1", "missing")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::NotFound(_)), "{error:?}");
    assert_eq!(error.code(), Some("RESOURCE_NOT_FOUND"));

    transport.reply(Reply::json(
        403,
        json!({"message": "This action is unauthorized."}),
    ));
    let error = client
        .routes()
        .inbound_rules()
        .list("r1")
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Permission(_)), "{error:?}");
}

#[tokio::test]
async fn inbound_rules_check_their_path_parameters_and_token() {
    let transport = MockTransport::new();
    let client = team_client(&transport);
    let body = CreateInboundRuleRequest::new(InboundRuleAction::Reject, vec!["x.example".into()]);
    for id in ["", ".", ".."] {
        let rules = client.routes().inbound_rules();
        for error in [
            rules.list(id).await.map(|_| ()).unwrap_err(),
            rules.create(id, &body).await.map(|_| ()).unwrap_err(),
            rules
                .update(id, "ir1", &Default::default())
                .await
                .map(|_| ())
                .unwrap_err(),
            rules.delete(id, "ir1").await.map(|_| ()).unwrap_err(),
        ] {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`route_id`"), "{error}");
        }
        for error in [
            rules
                .update("r1", id, &Default::default())
                .await
                .map(|_| ())
                .unwrap_err(),
            rules.delete("r1", id).await.map(|_| ()).unwrap_err(),
        ] {
            assert!(matches!(error, Error::Config(_)), "{id:?}: {error:?}");
            assert!(error.to_string().contains("`rule_id`"), "{error}");
        }
    }

    let error = sending_client(&transport)
        .routes()
        .inbound_rules()
        .create("r1", &body)
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(_)), "{error:?}");
    assert!(error.to_string().contains("team_token"), "{error}");
    assert_eq!(transport.count(), 0);
}
