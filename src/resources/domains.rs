use crate::client::Lettermint;
use crate::error::Result;
use crate::generated::operations as ops;
use crate::generated::types::{
    DnsVerificationSuccessResponse, DomainData, DomainListData, DomainMutationResponse,
    GetDomainQuery, ListDomainsQuery, ListDomainsResponse, MessageResponse, StoreDomainData,
    UpdateDomainProjectsData,
};
use crate::pagination::Paginator;
use crate::transport::CallOptions;

/// Sending domains. Team token. Returned by [`Lettermint::domains`].
#[derive(Clone)]
pub struct Domains {
    client: Lettermint,
}

super::opaque_debug!(Domains);

impl Domains {
    pub(crate) fn new(client: Lettermint) -> Self {
        Self { client }
    }

    /// Lists domains, one page at a time.
    pub async fn list(&self, query: &ListDomainsQuery) -> Result<ListDomainsResponse> {
        self.client
            .call::<ops::ListDomains>("domains.list", &[], query, None, CallOptions::default())
            .await
    }

    /// Iterates over every domain, following `next_cursor`.
    pub fn iterate(&self, query: &ListDomainsQuery) -> Paginator<DomainListData> {
        self.client
            .paginate::<ops::ListDomains>("domains.iterate", &[], query)
    }

    /// Adds a domain. `dkim_selector_prefix` chooses the prefix of the two managed DKIM selectors
    /// (`acme` gives `acme1` and `acme2`); without it, Lettermint picks a random prefix. It cannot
    /// be changed after the domain is created.
    pub async fn create(&self, body: &StoreDomainData) -> Result<DomainData> {
        self.client
            .call::<ops::CreateDomain>(
                "domains.create",
                &[],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }

    /// A domain. `query.include` adds `dnsRecords` or `projects`.
    pub async fn retrieve(&self, domain_id: &str, query: &GetDomainQuery) -> Result<DomainData> {
        self.client
            .call::<ops::GetDomain>(
                "domains.retrieve",
                &[domain_id],
                query,
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Deletes a domain.
    pub async fn delete(&self, domain_id: &str) -> Result<MessageResponse> {
        self.client
            .call::<ops::DeleteDomain>(
                "domains.delete",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Checks every DNS record of the domain. An inactive domain is an
    /// [`Error::Conflict`](crate::Error::Conflict) with the code `DOMAIN_INACTIVE`; reactivate it
    /// first with [`reactivate`](Self::reactivate).
    pub async fn verify_dns_records(
        &self,
        domain_id: &str,
    ) -> Result<DnsVerificationSuccessResponse> {
        self.client
            .call::<ops::VerifyDomainDnsRecords>(
                "domains.verify_dns_records",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Checks one DNS record of the domain. An inactive domain is an
    /// [`Error::Conflict`](crate::Error::Conflict) with the code `DOMAIN_INACTIVE`.
    pub async fn verify_dns_record(
        &self,
        domain_id: &str,
        record_id: &str,
    ) -> Result<MessageResponse> {
        self.client
            .call::<ops::VerifyDomainDnsRecord>(
                "domains.verify_dns_record",
                &[domain_id, record_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Reactivates an inactive domain. A domain becomes inactive when it is not verified for 30
    /// days: `deactivated_at` is then set, Lettermint removes its DKIM records, and the domain
    /// cannot send. For a domain with managed DKIM, reactivation creates two new DKIM CNAME
    /// records; update them in your DNS, because the old targets no longer exist. A domain with
    /// a DKIM TXT record keeps its record. The domain then starts verification again, with a new
    /// 30 days.
    ///
    /// Calling this for an active domain returns HTTP 200 and nothing changes. A domain that
    /// cannot be reactivated is an [`Error::Validation`](crate::Error::Validation) with the code
    /// `DOMAIN_REACTIVATION_UNAVAILABLE`.
    pub async fn reactivate(&self, domain_id: &str) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::ReactivateDomain>(
                "domains.reactivate",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Starts the managed DKIM upgrade of a `legacy_txt` domain. The response lists two new DKIM
    /// CNAME records with `verification_scope` `migration`; add them to your DNS. The current
    /// DKIM TXT record keeps signing until the upgrade completes. `dkim_transition` shows the
    /// progress: when its `state` is `ready_to_activate`, call
    /// [`activate_dkim_upgrade`](Self::activate_dkim_upgrade).
    ///
    /// Calling this again returns the upgrade that is in progress (HTTP 202). A domain that
    /// already uses managed DKIM returns HTTP 200 and nothing changes; both decode the same way.
    /// A domain that cannot be upgraded is an [`Error::Validation`](crate::Error::Validation)
    /// with the code `DKIM_UPGRADE_UNAVAILABLE`.
    pub async fn start_dkim_upgrade(&self, domain_id: &str) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::StartDomainDkimUpgrade>(
                "domains.start_dkim_upgrade",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Activates the managed DKIM upgrade. Lettermint checks both DKIM CNAME records again, then
    /// starts a grace period in which both keys are published. The upgrade completes at
    /// `dkim_transition.completes_after`, and `dkim_mode` then changes to `managed_cname`; after
    /// that you can remove the old DKIM TXT record.
    ///
    /// Calling this again during the grace period, or after the upgrade completed, returns HTTP
    /// 200 and nothing changes. Without an upgrade, or before both records are verified, it is an
    /// [`Error::Validation`](crate::Error::Validation) with the code `NO_DKIM_UPGRADE` or
    /// `DKIM_UPGRADE_NOT_READY`.
    pub async fn activate_dkim_upgrade(&self, domain_id: &str) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::ActivateDomainDkimUpgrade>(
                "domains.activate_dkim_upgrade",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Cancels the managed DKIM upgrade and removes its DKIM CNAME records. The domain keeps its
    /// DKIM TXT record. Without an upgrade in progress nothing changes, and a key rotation is
    /// never cancelled. After the grace period started, it is an
    /// [`Error::Validation`](crate::Error::Validation) with the code
    /// `DKIM_UPGRADE_IN_GRACE_PERIOD`.
    pub async fn cancel_dkim_upgrade(&self, domain_id: &str) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::CancelDomainDkimUpgrade>(
                "domains.cancel_dkim_upgrade",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Starts a key rotation for a domain with managed DKIM (HTTP 202). The DKIM CNAME records
    /// stay the same, so no DNS change is needed. Lettermint publishes the new key, then keeps
    /// both keys published during a grace period. Lettermint also rotates keys on a schedule, so
    /// you only need this to replace a key early.
    ///
    /// Calling this again during a rotation returns the rotation in progress. A domain without
    /// managed DKIM is an [`Error::Validation`](crate::Error::Validation) with the code
    /// `DKIM_ROTATION_UNAVAILABLE`.
    pub async fn rotate_dkim_key(&self, domain_id: &str) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::RotateDomainDkimKey>(
                "domains.rotate_dkim_key",
                &[domain_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Replaces the projects that may send from the domain.
    pub async fn update_projects(
        &self,
        domain_id: &str,
        body: &UpdateDomainProjectsData,
    ) -> Result<DomainMutationResponse> {
        self.client
            .call::<ops::UpdateDomainProjects>(
                "domains.update_projects",
                &[domain_id],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }
}
