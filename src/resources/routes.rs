use crate::client::Lettermint;
use crate::error::Result;
use crate::generated::operations as ops;
use crate::generated::types::{
    CreateInboundRuleRequest, GetRouteQuery, InboundDomainVerificationResponse,
    InboundRuleListResponse, InboundRuleMutationResponse, ListRoutesQuery, ListRoutesResponse,
    MessageResponse, RouteData, RouteListData, RouteMutationResponse, StoreRouteData,
    UpdateInboundRuleRequest, UpdateRouteData,
};
use crate::pagination::Paginator;
use crate::transport::CallOptions;

/// Routes of a project. Team token. Returned by [`Lettermint::routes`].
#[derive(Clone)]
pub struct Routes {
    client: Lettermint,
}

/// The inbound rules of an inbound route. Team token. Returned by [`Routes::inbound_rules`].
///
/// A rule allows, quarantines or rejects the email of a list of senders, each an email address
/// or a domain that also covers its subdomains. Rules are checked in order, and the first rule
/// that matches the From address of a message decides it:
///
/// - `allow` skips the spam threshold, but only for senders that pass DMARC, or aligned DKIM or
///   SPF; other senders fall through to the next rule.
/// - `quarantine` holds the message in quarantine, whatever its spam score.
/// - `reject` refuses the message during the SMTP transaction with a 550 reply. It is not stored
///   or billed.
///
/// Messages that no rule matches follow the route's `inbound_unmatched_action`. A route has up
/// to 50 rules and 1,000 senders together. A sender can be in only one rule with the same
/// action; a duplicate is an [`Error::Validation`](crate::Error::Validation). Changes apply to
/// the next inbound message.
#[derive(Clone)]
pub struct RouteInboundRules {
    client: Lettermint,
}

super::opaque_debug!(Routes, RouteInboundRules);

impl Routes {
    pub(crate) fn new(client: Lettermint) -> Self {
        Self { client }
    }

    /// The inbound rules of an inbound route.
    pub fn inbound_rules(&self) -> RouteInboundRules {
        RouteInboundRules {
            client: self.client.clone(),
        }
    }

    /// Lists the routes of a project, one page at a time.
    pub async fn list(
        &self,
        project_id: &str,
        query: &ListRoutesQuery,
    ) -> Result<ListRoutesResponse> {
        self.client
            .call::<ops::ListRoutes>(
                "routes.list",
                &[project_id],
                query,
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Iterates over every route of a project, following `next_cursor`.
    pub fn iterate(&self, project_id: &str, query: &ListRoutesQuery) -> Paginator<RouteListData> {
        self.client
            .paginate::<ops::ListRoutes>("routes.iterate", &[project_id], query)
    }

    /// Creates a route in a project.
    pub async fn create(
        &self,
        project_id: &str,
        body: &StoreRouteData,
    ) -> Result<RouteMutationResponse> {
        self.client
            .call::<ops::CreateRoute>(
                "routes.create",
                &[project_id],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }

    /// A route.
    pub async fn retrieve(&self, route_id: &str, query: &GetRouteQuery) -> Result<RouteData> {
        self.client
            .call::<ops::GetRoute>(
                "routes.retrieve",
                &[route_id],
                query,
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Updates a route.
    pub async fn update(
        &self,
        route_id: &str,
        body: &UpdateRouteData,
    ) -> Result<RouteMutationResponse> {
        self.client
            .call::<ops::UpdateRoute>(
                "routes.update",
                &[route_id],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }

    /// Deletes a route.
    pub async fn delete(&self, route_id: &str) -> Result<MessageResponse> {
        self.client
            .call::<ops::DeleteRoute>(
                "routes.delete",
                &[route_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Checks the DNS of an inbound route's custom domain.
    pub async fn verify_inbound_domain(
        &self,
        route_id: &str,
    ) -> Result<InboundDomainVerificationResponse> {
        self.client
            .call::<ops::VerifyRouteInboundDomain>(
                "routes.verify_inbound_domain",
                &[route_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }
}

impl RouteInboundRules {
    /// The inbound rules of a route, in the order they are checked. A route has up to 50 rules,
    /// so the list is not paginated.
    pub async fn list(&self, route_id: &str) -> Result<InboundRuleListResponse> {
        self.client
            .call::<ops::ListRouteInboundRules>(
                "routes.inbound_rules.list",
                &[route_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }

    /// Adds an inbound rule to a route (HTTP 201). Without `position` the rule goes below the
    /// other rules; position 1 is checked first.
    pub async fn create(
        &self,
        route_id: &str,
        body: &CreateInboundRuleRequest,
    ) -> Result<InboundRuleMutationResponse> {
        self.client
            .call::<ops::CreateRouteInboundRule>(
                "routes.inbound_rules.create",
                &[route_id],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }

    /// Changes an inbound rule (`PATCH`). Fields that are `None` are left out and stay
    /// unchanged. `senders` replaces the current senders of the rule. Moving a rule to a
    /// `position` shifts the other rules to make room.
    pub async fn update(
        &self,
        route_id: &str,
        rule_id: &str,
        body: &UpdateInboundRuleRequest,
    ) -> Result<InboundRuleMutationResponse> {
        self.client
            .call::<ops::UpdateRouteInboundRule>(
                "routes.inbound_rules.update",
                &[route_id, rule_id],
                &(),
                Some(body),
                CallOptions::default(),
            )
            .await
    }

    /// Deletes an inbound rule. The rules below it move up one position.
    pub async fn delete(&self, route_id: &str, rule_id: &str) -> Result<MessageResponse> {
        self.client
            .call::<ops::DeleteRouteInboundRule>(
                "routes.inbound_rules.delete",
                &[route_id, rule_id],
                &(),
                None,
                CallOptions::default(),
            )
            .await
    }
}
