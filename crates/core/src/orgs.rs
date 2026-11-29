//! Organizations and memberships.
//!
//! A tenant in oxsum is an organization: its balance, its ledger, its API keys. Every user
//! gets a personal organization at signup, so the common case is "an organization with one
//! member" and the pages never have to surface the organization layer. See docs/decisions.md,
//! "a tenant is an organization".
//!
//! Membership itself is managed here, and it is a *person's* action: [`MembershipActor`] is
//! built from a session's role, and an API key never has one. The rules — only an owner or an
//! admin, an admin may not touch an owner, the last owner is protected, ownership moves only
//! through [`Db::transfer_ownership`] — live in this module, so the REST endpoints and the
//! dashboard's server functions refuse exactly the same calls. See docs/decisions.md,
//! "membership management is a person's action".

use serde::Serialize;
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::db::Db;
use crate::display::DisplayCurrency;
use crate::error::WalletError;
use crate::wallet::{ListPage, ORG_ADMISSION_LOCK};
use crate::webhooks::ORG_SUSPENDED;

/// Whether an organization is one person's or a team's. product.md: a personal
/// organization flips to `team` when its first member joins; the ledger does not move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// One person's organization, created at signup.
    Personal,
    /// An organization with more than one member.
    Team,
}

impl Kind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Personal => "personal",
            Self::Team => "team",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, WalletError> {
        match raw {
            "personal" => Ok(Self::Personal),
            "team" => Ok(Self::Team),
            other => Err(malformed("organizations.kind", other)),
        }
    }
}

/// A member's role in an organization. product.md's platform admin is a deployment-level
/// identity on the user, not a role here.
///
/// Stored from the first membership so product.md's rules ("members manage their own keys,
/// admins manage all") need no migration when sessions make a user the acting principal.
/// Roles constrain personal sessions; consumption keys carry only their own scope
/// (see [`crate::Principal::key_scope`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// The single owner seat, transferred rather than assigned.
    Owner,
    /// May manage members and keys, but may not act on an owner.
    Admin,
    /// Manages their own keys and resources.
    Member,
}

impl Role {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Member => "member",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self, WalletError> {
        match raw {
            "owner" => Ok(Self::Owner),
            "admin" => Ok(Self::Admin),
            "member" => Ok(Self::Member),
            other => Err(malformed("memberships.role", other)),
        }
    }
}

/// An organization as the API presents it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Organization {
    /// Organization identifier.
    pub id: Uuid,
    /// Display name of the organization.
    pub name: String,
    /// The ledger's tenant id: `ledger_<tenant_id>` is this organization's schema.
    pub tenant_id: String,
    /// Whether this is a personal or team organization.
    pub kind: Kind,
    /// When the organization was created.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// The fiat unit this organization displays its credit figures in (issue #257)
    /// — presentational only; the ledger keeps integer minor units and no proof
    /// ever carries it. `None` renders credits alone.
    pub display_currency: Option<DisplayCurrency>,
}

/// An organization as the platform admin lists it: identity, kind, headcount, and the
/// tenant id its ledger answers to. The tenant id is internal — it is how the wallet
/// is opened, not something an answer reports.
#[derive(Debug, Clone)]
pub struct AdminOrganization {
    /// Organization identifier.
    pub id: Uuid,
    /// Display name of the organization.
    pub name: String,
    /// The ledger's tenant id, used to open the wallet.
    pub tenant_id: String,
    /// Whether this is a personal or team organization.
    pub kind: Kind,
    /// How many people belong: a personal organization is normally one, a team's more.
    pub members: i64,
    /// Days a finalized statement's payment has before it falls due (issue #124).
    pub payment_terms_days: i32,
    /// The tier profile assigned (issue #158): a capability package — limits and
    /// allowlists — never a pricing input. `None` when it carries none.
    pub tier: Option<String>,
    /// An applicable manual, dunning or archive timestamp. This compatibility
    /// projection is `None` only when all admission restrictions are clear.
    pub suspended_at: Option<OffsetDateTime>,
    /// Days past a finalized statement's due date before the dunning sweep
    /// suspends the organization's spend (issue #258); `None` disables the
    /// automation.
    pub dunning_grace_days: Option<i32>,
    /// Set when the dunning sweep itself placed the suspension — the marker
    /// that lets the sweep reinstate the organization it cut off without
    /// ever lifting a suspension the operator set by hand.
    pub dunning_suspended_at: Option<OffsetDateTime>,
    /// The fiat unit this organization displays its credit figures in (issue #257);
    /// `None` renders credits alone.
    pub display_currency: Option<DisplayCurrency>,
    /// When the organization was created.
    pub created_at: OffsetDateTime,
}

/// One membership as the dashboard lists it: who holds it, in which role, since when.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    /// Account identifier of the member.
    pub user_id: Uuid,
    /// Login email of the member.
    pub email: String,
    /// Role the member holds in the organization.
    pub role: Role,
    /// The member's committed-spend cap across every key they minted
    /// (issue #162); `None` carries no cap.
    pub budget_limit_minor: Option<i64>,
    /// The team the member belongs to (issue #440); `None` means unassigned —
    /// no team cap applies to the member's keys.
    pub team_id: Option<Uuid>,
    /// When the member joined the organization.
    #[serde(with = "time::serde::rfc3339")]
    pub joined_at: OffsetDateTime,
}

/// An organization the user belongs to, with their role in it: the organization
/// switcher's list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserOrganization {
    /// The organization.
    pub organization: Organization,
    /// The user's role in that organization.
    pub role: Role,
}

/// The ownership after a transfer: the new owner, and the owner who transferred it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ownership {
    /// The member who now owns the organization.
    pub owner: Member,
    /// The transferring owner, in their new role (an admin).
    pub previous_owner: Member,
}

/// Who a membership operation acts for: the person, and the role the session carries.
///
/// Built by the credential layer — [`crate::Principal::membership_actor`] on the REST surface,
/// the session principal on the pages — so both surfaces hand the same thing to [`Db`], and
/// the rules below are the only place they are written down. There is deliberately no variant
/// for an API key: a key is not a person and names no role.
#[derive(Debug, Clone, Copy)]
pub struct MembershipActor {
    /// The acting person's account identifier.
    pub user_id: Uuid,
    /// The role the session carries.
    pub role: Role,
}

impl MembershipActor {
    /// Refuses anyone but an owner or an admin. The first check of every membership write,
    /// so a member cannot reach one however the endpoint is written.
    pub(crate) fn authorized(self) -> Result<Self, WalletError> {
        match self.role {
            Role::Owner | Role::Admin => Ok(self),
            Role::Member => Err(WalletError::Forbidden(
                "only an owner or an admin may manage members".into(),
            )),
        }
    }
}

/// The role a member may be changed to. Ownership is not one of them: it is a single seat,
/// moved by [`Db::transfer_ownership`], so no role change can promote anyone.
fn assignable(role: Role) -> Result<Role, WalletError> {
    match role {
        Role::Owner => Err(WalletError::InvalidInput(
            "ownership is transferred, not assigned: an organization has exactly one owner".into(),
        )),
        Role::Admin | Role::Member => Ok(role),
    }
}

/// One `AdminOrganization` out of the shared `SELECT` the organization lists run;
/// `pub(crate)` for statements' billable-organizations read, which runs the same
/// column set.
pub(crate) fn admin_organization(
    row: &sqlx::postgres::PgRow,
) -> Result<AdminOrganization, WalletError> {
    Ok(AdminOrganization {
        id: row.try_get("organization_id")?,
        name: row.try_get("name")?,
        tenant_id: row.try_get("tenant_id")?,
        kind: Kind::parse(&row.try_get::<String, _>("kind")?)?,
        members: row.try_get("members")?,
        payment_terms_days: row.try_get("payment_terms_days")?,
        tier: row.try_get("tier")?,
        suspended_at: row.try_get("suspended_at")?,
        dunning_grace_days: row.try_get("dunning_grace_days")?,
        dunning_suspended_at: row.try_get("dunning_suspended_at")?,
        display_currency: display_currency_pair(
            row.try_get("display_currency")?,
            row.try_get("display_rate_per_credit")?,
        )?,
        created_at: row.try_get("created_at")?,
    })
}

/// Reads the display-currency pair off two raw column values — shared by
/// [`organization_from_row`], [`admin_organization`] and the session row's
/// manual `Organization` construction, which all read different projections
/// of the same table. The columns always move together (migration 0043's
/// `organizations_display_pair`), so a half-pair cannot come out of storage;
/// `decimals` is not stored — it is the render's own choice, and the default
/// renders the conventional two places.
///
/// # Errors
///
/// [`WalletError::InvalidInput`] on a half-pair or a malformed value — which a
/// stored row cannot carry, so a failure here means a contract broke.
pub(crate) fn display_currency_pair(
    code: Option<String>,
    rate: Option<String>,
) -> Result<Option<DisplayCurrency>, WalletError> {
    Ok(
        crate::display::display_currency(code.as_deref(), rate.as_deref(), 2)?
            .map(|display| display.currency().clone()),
    )
}

impl Db {
    /// The tenant id of one organization — the wallet its money posts to — or
    /// `None` when no organization carries the id.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn tenant_for_organization(
        &self,
        organization_id: Uuid,
    ) -> Result<Option<String>, WalletError> {
        sqlx::query_scalar("SELECT tenant_id FROM oxsum.organizations WHERE organization_id=$1")
            .bind(organization_id)
            .fetch_optional(self.pool())
            .await
            .map_err(Into::into)
    }

    /// Every organization, oldest first, with its headcount: what the callers
    /// that genuinely need the whole table (the month-close across every
    /// ledger, the anomaly scan across every organization) iterate. Balances
    /// are read per organization through the wallet by the caller — this is
    /// the identity list, not the money.
    ///
    /// Reads go through [`organizations_page`](Self::organizations_page) a
    /// page at a time rather than one unbounded `SELECT`, so a long table
    /// walks instead of landing in a single read. Callers listing for a page
    /// of their own use `organizations_page` directly.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn organizations(&self) -> Result<Vec<AdminOrganization>, WalletError> {
        let mut organizations = Vec::new();
        let mut after = None;
        loop {
            let page = self.organizations_page(after, 100).await?;
            let done = page.next_cursor.is_none();
            after = page.next_cursor;
            organizations.extend(page.rows);
            if done {
                return Ok(organizations);
            }
        }
    }

    /// The organizations, page by page, oldest first (issue #93): at most `limit`
    /// rows, with `next_cursor` naming the keyset `after` resumes at — `None` at
    /// the table's end.
    ///
    /// `after` is `(created_at, organization_id)`, the last row of the previous
    /// page: `created_at` alone cannot order this list — two registrations in the
    /// same instant would share it — so the id breaks the tie and every row comes
    /// back exactly once.
    ///
    /// One row past `limit` is fetched to learn whether more remain, so an exactly
    /// full last page does not answer a cursor that resolves to nothing.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn organizations_page(
        &self,
        after: Option<(OffsetDateTime, Uuid)>,
        limit: usize,
    ) -> Result<ListPage<AdminOrganization, (OffsetDateTime, Uuid)>, WalletError> {
        let (created_at, id) = after.unzip();
        let wanted = limit.clamp(1, 100) as i64;
        let rows = sqlx::query(
            "SELECT o.organization_id, o.name, o.tenant_id, o.kind, o.created_at, o.payment_terms_days, o.tier, COALESCE(o.suspended_at,o.dunning_suspended_at,(SELECT c.archived_at FROM oxsum.customer_profiles c WHERE c.organization_id=o.organization_id AND c.state='archived')) AS suspended_at, \
             o.dunning_grace_days, o.dunning_suspended_at, o.display_currency, o.display_rate_per_credit, \
             count(m.user_id) AS members \
             FROM oxsum.organizations o LEFT JOIN oxsum.memberships m USING (organization_id) \
             WHERE $1::timestamptz IS NULL OR o.created_at > $1 \
                OR (o.created_at = $1 AND o.organization_id > $2) \
             GROUP BY o.organization_id ORDER BY o.created_at, o.organization_id LIMIT $3",
        )
        .bind(created_at)
        .bind(id)
        .bind(wanted + 1)
        .fetch_all(self.pool())
        .await?;
        let mut organizations = Vec::with_capacity(rows.len().min(wanted as usize));
        for row in rows.iter().take(wanted as usize) {
            organizations.push(admin_organization(row)?);
        }
        let next_cursor = (rows.len() as i64 > wanted)
            .then(|| organizations.last().map(|o| (o.created_at, o.id)))
            .flatten();
        Ok(ListPage {
            rows: organizations,
            next_cursor,
        })
    }

    /// The tenant id of the organization carrying `name`, or `None` when none does.
    ///
    /// Names are not unique — two organizations may share one — so the read
    /// answers the *first* matching tenant id in creation order. This is a
    /// convenience lookup for trusted code, never an authorization identity.
    /// Public evidence uses a fixed fixture; customer reads use IDs and scope.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn tenant_id_named(&self, name: &str) -> Result<Option<String>, WalletError> {
        sqlx::query_scalar(
            "SELECT tenant_id FROM oxsum.organizations WHERE name = $1 \
             ORDER BY created_at LIMIT 1",
        )
        .bind(name)
        .fetch_optional(self.pool())
        .await
        .map_err(Into::into)
    }

    /// One organization by id, for the platform admin — `NOT_FOUND` whether the id
    /// never existed or was never an organization.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] when no organization carries the id; storage
    /// failures surface as [`WalletError`].
    pub async fn organization_by_id(&self, id: Uuid) -> Result<AdminOrganization, WalletError> {
        let row = sqlx::query(
            "SELECT o.organization_id, o.name, o.tenant_id, o.kind, o.created_at, o.payment_terms_days, o.tier, COALESCE(o.suspended_at,o.dunning_suspended_at,(SELECT c.archived_at FROM oxsum.customer_profiles c WHERE c.organization_id=o.organization_id AND c.state='archived')) AS suspended_at, o.dunning_grace_days, o.dunning_suspended_at,              o.display_currency, o.display_rate_per_credit,              count(m.user_id) AS members              FROM oxsum.organizations o LEFT JOIN oxsum.memberships m USING (organization_id)              WHERE o.organization_id = $1 GROUP BY o.organization_id",
        )
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .ok_or_else(|| WalletError::NotFound("the organization is not known".into()))?;
        admin_organization(&row)
    }

    /// Every organization `user_id` belongs to, oldest membership first, with the
    /// role they hold — the list the organization switcher offers.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn organizations_of(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<UserOrganization>, WalletError> {
        let rows = sqlx::query(
            "SELECT o.organization_id, o.name, o.tenant_id, o.kind, o.created_at, m.role,              o.display_currency, o.display_rate_per_credit              FROM oxsum.memberships m JOIN oxsum.organizations o USING (organization_id)              WHERE m.user_id = $1 ORDER BY m.created_at, m.organization_id",
        )
        .bind(user_id)
        .fetch_all(self.pool())
        .await?;
        let mut organizations = Vec::with_capacity(rows.len());
        for row in &rows {
            organizations.push(UserOrganization {
                organization: organization_from_row(row)?,
                role: Role::parse(&row.try_get::<String, _>("role")?)?,
            });
        }
        Ok(organizations)
    }

    /// Creates a `team` organization — its own tenant id, its own ledger — and makes
    /// `user_id` its owner, in one transaction.
    ///
    /// The kind is fixed: a `personal` organization is exactly what signup makes, so
    /// no caller chooses it. The same name rule signup applies holds here.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] for an empty or overlong name; storage failures
    /// surface as [`WalletError`].
    pub async fn create_team_organization(
        &self,
        user_id: Uuid,
        name: &str,
    ) -> Result<Organization, WalletError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(WalletError::InvalidInput("name must not be empty".into()));
        }
        if name.chars().count() > 80 {
            return Err(WalletError::InvalidInput(
                "name must be at most 80 characters".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        let organization = insert(&mut tx, Uuid::new_v4(), name, Kind::Team).await?;
        add_member(&mut tx, organization.id, user_id, Role::Owner).await?;
        tx.commit().await?;
        Ok(organization)
    }

    /// The members of an organization, oldest first: what the dashboard's members page
    /// lists. Invitations do not exist yet, so today this is everyone the organization
    /// has.
    ///
    /// Readable by any member of the organization: reading who is in it is not a management
    /// action (docs/decisions.md, issue #61). The caller arrives here through a session
    /// resolved against `memberships`, so an organization's list is only ever read by
    /// someone in it.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    /// The committed-spend cap one member's seat carries (issue #232): `None`
    /// when the seat has no limit — or when there is no seat, the same answer
    /// `members` gives for an id that is not in.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn membership_budget(
        &self,
        organization_id: Uuid,
        user_id: Uuid,
    ) -> Result<Option<i64>, WalletError> {
        Ok(sqlx::query_scalar::<_, Option<i64>>(
            "SELECT budget_limit_minor FROM oxsum.memberships \
             WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(organization_id)
        .bind(user_id)
        .fetch_optional(self.pool())
        .await?
        .flatten())
    }

    /// The members of an organization, oldest first — the dashboard's members
    /// list, readable by any member of the organization.
    ///
    /// # Errors
    ///
    /// Storage failures surface as [`WalletError`].
    pub async fn members(&self, organization_id: Uuid) -> Result<Vec<Member>, WalletError> {
        let rows = sqlx::query(
            "SELECT m.user_id, u.email, m.role, m.budget_limit_minor, m.team_id, m.created_at \
             FROM oxsum.memberships m JOIN oxsum.users u USING (user_id) \
             WHERE m.organization_id = $1 ORDER BY m.created_at",
        )
        .bind(organization_id)
        .fetch_all(self.pool())
        .await?;
        let mut members = Vec::with_capacity(rows.len());
        for row in &rows {
            members.push(member_from_row(row)?);
        }
        Ok(members)
    }

    /// Trusted demo provisioning only. Production membership enrollment uses
    /// invitations and recipient consent; this helper is not public API.
    pub(crate) async fn provision_member(
        &self,
        organization_id: Uuid,
        acting: MembershipActor,
        email: &str,
    ) -> Result<Member, WalletError> {
        acting.authorized()?;
        let email = crate::users::validate_email(email)?;
        let normalized = email.to_lowercase();
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_organization(&mut tx, organization_id).await?;
        current_manager(&mut tx, organization_id, acting.user_id).await?;
        let row = sqlx::query("SELECT user_id, email FROM oxsum.users WHERE email_normalized = $1")
            .bind(&normalized)
            .fetch_optional(tx.connection())
            .await?;
        let Some(row) = row else {
            return Err(WalletError::NotFound(format!(
                "no account with the email {email}"
            )));
        };
        let user_id: Uuid = row.try_get("user_id")?;
        let stored_email: String = row.try_get("email")?;
        let joined_at = add_member(&mut tx, organization_id, user_id, Role::Member).await?;
        sqlx::query(
            "UPDATE oxsum.organizations SET kind = 'team' \
             WHERE organization_id = $1 AND kind = 'personal' \
               AND (SELECT count(*) FROM oxsum.memberships WHERE organization_id = $1) > 1",
        )
        .bind(organization_id)
        .execute(tx.connection())
        .await?;
        tx.commit().await?;
        Ok(Member {
            user_id,
            email: stored_email,
            role: Role::Member,
            budget_limit_minor: None,
            team_id: None,
            joined_at,
        })
    }

    /// Removes a membership. The user and their own organization are untouched.
    ///
    /// An admin may not remove an owner, and no one may remove the last owner: an
    /// organization always has an owner, so ownership has to be transferred first. Removing
    /// a user who is not a member of this organization is [`WalletError::NotFound`], never a
    /// silent success.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] for a member, and for an admin naming an owner;
    /// [`WalletError::NotFound`] for a user who is not a member; [`WalletError::Conflict`] for
    /// the organization's last owner.
    pub async fn remove_member(
        &self,
        organization_id: Uuid,
        acting: MembershipActor,
        user_id: Uuid,
    ) -> Result<Member, WalletError> {
        let acting = acting.authorized()?;
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_organization(&mut tx, organization_id).await?;
        let acting = current_manager(&mut tx, organization_id, acting.user_id).await?;
        let target = locked_member(&mut tx, organization_id, user_id)
            .await?
            .ok_or_else(not_a_member)?;
        if target.role == Role::Owner {
            if acting.role == Role::Admin {
                return Err(admin_on_owner("remove"));
            }
            if owner_count(&mut tx, organization_id).await? <= 1 {
                return Err(last_owner("removed"));
            }
        }
        sqlx::query("DELETE FROM oxsum.memberships WHERE organization_id = $1 AND user_id = $2")
            .bind(organization_id)
            .bind(user_id)
            .execute(tx.connection())
            .await?;
        tx.commit().await?;
        Ok(target)
    }

    /// Changes a member's role. `Owner` is refused: ownership is transferred, not assigned.
    ///
    /// An admin may not change an owner's role, and the last owner cannot be demoted. Setting
    /// the role a member already has answers the membership unchanged, so a retry is not an
    /// error.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] for a member, and for an admin naming an owner;
    /// [`WalletError::InvalidInput`] when the role is `owner`; [`WalletError::NotFound`] for a
    /// user who is not a member; [`WalletError::Conflict`] for the organization's last owner.
    pub async fn change_member_role(
        &self,
        organization_id: Uuid,
        acting: MembershipActor,
        user_id: Uuid,
        role: Role,
    ) -> Result<Member, WalletError> {
        self.update_member(organization_id, acting, user_id, Some(role), None, None)
            .await
    }

    /// Changes a member's role and/or spend budget in one write (issue #162).
    ///
    /// `role` is the [`change_member_role`](Self::change_member_role) change — `None`
    /// leaves it; `budget` is the double option the PATCH needs: `None` leaves the
    /// cap alone, `Some(None)` clears it, `Some(Some(limit))` sets it. The cap is
    /// what the member's keys may commit in total — settled charges plus
    /// outstanding holds — enforced inside `hold_for_key`'s locked window.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] when neither field is present, when the role is
    /// `owner`, or when the budget is negative; the membership rules of
    /// [`change_member_role`](Self::change_member_role) hold for the role half, and a
    /// budget change on anyone carries no owner restriction — a cap never promotes.
    pub async fn update_member(
        &self,
        organization_id: Uuid,
        acting: MembershipActor,
        user_id: Uuid,
        role: Option<Role>,
        budget: Option<Option<i64>>,
        team: Option<Option<Uuid>>,
    ) -> Result<Member, WalletError> {
        let acting = acting.authorized()?;
        if role.is_none() && budget.is_none() && team.is_none() {
            return Err(WalletError::InvalidInput(
                "at least one of role, budgetLimitMinor and teamId must be present".into(),
            ));
        }
        let role = role.map(assignable).transpose()?;
        if let Some(Some(limit)) = budget
            && limit < 0
        {
            return Err(WalletError::InvalidInput(
                "budgetLimitMinor may not be negative".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_organization(&mut tx, organization_id).await?;
        let acting = current_manager(&mut tx, organization_id, acting.user_id).await?;
        let mut target = locked_member(&mut tx, organization_id, user_id)
            .await?
            .ok_or_else(not_a_member)?;
        if let Some(role) = role {
            if target.role == Role::Owner {
                if acting.role == Role::Admin {
                    return Err(admin_on_owner("change the role of"));
                }
                if owner_count(&mut tx, organization_id).await? <= 1 {
                    return Err(last_owner("demoted"));
                }
            }
            if target.role != role {
                sqlx::query(
                    "UPDATE oxsum.memberships SET role = $3 \
                     WHERE organization_id = $1 AND user_id = $2",
                )
                .bind(organization_id)
                .bind(user_id)
                .bind(role.as_str())
                .execute(tx.connection())
                .await?;
                target.role = role;
            }
        }
        if let Some(budget) = budget
            && target.budget_limit_minor != budget
        {
            sqlx::query(
                "UPDATE oxsum.memberships SET budget_limit_minor = $3 \
                 WHERE organization_id = $1 AND user_id = $2",
            )
            .bind(organization_id)
            .bind(user_id)
            .bind(budget)
            .execute(tx.connection())
            .await?;
            // The re-set budget re-arms the member's threshold latches
            // (issue #232), the way the key PATCH clears its forecast date.
            sqlx::query(
                "DELETE FROM oxsum.budget_threshold_fires \
                 WHERE scope = 'member' AND scope_id = $1",
            )
            .bind(user_id)
            .execute(tx.connection())
            .await?;
            target.budget_limit_minor = budget;
        }
        if let Some(team) = team
            && target.team_id != team
        {
            // The team must belong to this organization — a FK violation on a
            // cross-organization id surfaces as the same NotFound the member
            // check answers, never a silent cross-tenant assignment.
            if let Some(team_id) = team {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM oxsum.teams \
                     WHERE organization_id = $1 AND team_id = $2)",
                )
                .bind(organization_id)
                .bind(team_id)
                .fetch_one(tx.connection())
                .await?;
                if !exists {
                    return Err(WalletError::NotFound("no team with that id".into()));
                }
            }
            sqlx::query(
                "UPDATE oxsum.memberships SET team_id = $3 \
                 WHERE organization_id = $1 AND user_id = $2",
            )
            .bind(organization_id)
            .bind(user_id)
            .bind(team)
            .execute(tx.connection())
            .await?;
            target.team_id = team;
        }
        tx.commit().await?;
        Ok(target)
    }

    /// Suspends or reinstates an organization's spend (issue #162).
    ///
    /// Manual suspension stamps `suspended_at`; reinstatement clears only it.
    /// Dunning and archive reasons are independent. A suspended
    /// organization's new holds refuse while its in-flight holds still settle,
    /// and money-in still lands so the line can be repaid — the flag gates
    /// admission, not the ledger. Answers whether the state actually changed:
    /// a replayed suspend is the same state and emits nothing.
    ///
    /// Suspending enqueues one `org.suspended` delivery per subscribed webhook
    /// endpoint inside the same transaction, so the flag and the notification
    /// commit or roll back together.
    ///
    /// The flip serializes against hold admission through the org-admission
    /// advisory lock: `hold_for_key` holds it shared for its whole check, so an
    /// exclusive waiter here means a hold either admitted before the flag or
    /// reads it — no hold slips between the read and the commit.
    ///
    /// # Errors
    ///
    /// [`WalletError::NotFound`] when no organization carries the id; storage
    /// failures surface as [`WalletError`].
    pub async fn set_suspended(
        &self,
        organization_id: Uuid,
        suspended: bool,
    ) -> Result<bool, WalletError> {
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1 || $2::text, 0))")
            .bind(ORG_ADMISSION_LOCK)
            .bind(organization_id.to_string())
            .execute(tx.connection())
            .await?;
        let changed = sqlx::query(
            "UPDATE oxsum.organizations \
             SET suspended_at = CASE WHEN $2 THEN COALESCE(suspended_at, now()) END \
             WHERE organization_id = $1 \
               AND (suspended_at IS NOT NULL) <> $2 \
             RETURNING organization_id",
        )
        .bind(organization_id)
        .bind(suspended)
        .fetch_optional(tx.connection())
        .await?
        .is_some();
        if changed && suspended {
            Self::enqueue_event(
                &mut tx,
                organization_id,
                ORG_SUSPENDED,
                serde_json::json!({ "organizationId": organization_id }),
            )
            .await?;
        }
        tx.commit().await?;
        Ok(changed)
    }

    /// Sets the fiat unit the organization displays its credit figures in
    /// (issue #257) — a code plus the rate at which one credit renders.
    /// `None` clears the pair: the organization renders credits alone.
    ///
    /// Presentational only: the write touches no ledger and moves no money, so
    /// an old bill still verifies byte-for-byte after the display changes —
    /// the proof covers the charge, never what it rendered as.
    ///
    /// # Errors
    ///
    /// [`WalletError::InvalidInput`] on a malformed code or a non-positive rate,
    /// and on a half-pair — the two set together or clear together;
    /// [`WalletError::NotFound`] for an unknown organization.
    pub async fn set_display_currency(
        &self,
        organization_id: Uuid,
        display: Option<DisplayCurrency>,
    ) -> Result<(), WalletError> {
        // Validate through the same parser the reader runs, so a write cannot
        // store what a read would fail on. A `Some` pair always parses to a
        // `Some` display — the `?` below carries the malformed case out.
        let (code, rate) = match &display {
            Some(currency) => {
                let checked = crate::display::display_currency(
                    Some(&currency.code),
                    Some(&currency.rate_per_credit),
                    currency.decimals,
                )?;
                let checked = checked.map(|d| d.currency().clone());
                match checked {
                    Some(display) => (Some(display.code), Some(display.rate_per_credit)),
                    None => (None, None),
                }
            }
            None => (None, None),
        };
        let updated = sqlx::query(
            "UPDATE oxsum.organizations \
             SET display_currency = $2, display_rate_per_credit = $3 \
             WHERE organization_id = $1",
        )
        .bind(organization_id)
        .bind(code)
        .bind(rate)
        .execute(self.pool())
        .await?;
        if updated.rows_affected() == 0 {
            return Err(WalletError::NotFound(
                "the organization is not known".into(),
            ));
        }
        Ok(())
    }

    /// Transfers ownership: the named member becomes the owner and the acting owner becomes
    /// an admin, in one transaction, so the organization has exactly one owner before and
    /// after.
    ///
    /// Only an owner may call this, so the owner seat is never moved by an admin or a member.
    /// The target must be a member of the same organization, and cannot already be the owner:
    /// this moves the seat rather than creating a second one.
    ///
    /// # Errors
    ///
    /// [`WalletError::Forbidden`] for an admin or a member; [`WalletError::NotFound`] for a
    /// user who is not a member of this organization; [`WalletError::Conflict`] when the
    /// target already owns the organization.
    pub async fn transfer_ownership(
        &self,
        organization_id: Uuid,
        acting: MembershipActor,
        user_id: Uuid,
    ) -> Result<Ownership, WalletError> {
        let acting = acting.authorized()?;
        if acting.role != Role::Owner {
            return Err(WalletError::Forbidden(
                "only an owner may transfer ownership".into(),
            ));
        }
        let mut tx = crate::FinancialOp::begin(self.pool()).await?;
        lock_organization(&mut tx, organization_id).await?;
        let owner = locked_member(&mut tx, organization_id, user_id)
            .await?
            .ok_or_else(not_a_member)?;
        if owner.role == Role::Owner {
            return Err(WalletError::Conflict(
                "that member already owns this organization".into(),
            ));
        }
        // The acting owner's own row, read under the lock: the membership this session names
        // is the authority for the transfer, and the response states what it became.
        let mut previous_owner = locked_member(&mut tx, organization_id, acting.user_id)
            .await?
            .ok_or_else(not_a_member)?;
        if previous_owner.role != Role::Owner {
            return Err(WalletError::Forbidden(
                "only an owner may transfer ownership".into(),
            ));
        }
        sqlx::query(
            "UPDATE oxsum.memberships SET role = $3 WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(organization_id)
        .bind(user_id)
        .bind(Role::Owner.as_str())
        .execute(tx.connection())
        .await?;
        sqlx::query(
            "UPDATE oxsum.memberships SET role = $3 WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(organization_id)
        .bind(acting.user_id)
        .bind(Role::Admin.as_str())
        .execute(tx.connection())
        .await?;
        previous_owner.role = Role::Admin;
        tx.commit().await?;
        Ok(Ownership {
            owner: Member {
                role: Role::Owner,
                ..owner
            },
            previous_owner,
        })
    }
}

/// Serializes every membership write of one organization.
///
/// The rules count owners and change two rows together, so they need one writer at a time:
/// the organization row is the lock, taken for the whole transaction. A concurrent transfer
/// and removal therefore cannot both see the same owner count and both act on it.
pub(crate) async fn lock_organization(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
) -> Result<(), WalletError> {
    sqlx::query(
        "SELECT organization_id FROM oxsum.organizations WHERE organization_id = $1 FOR UPDATE",
    )
    .bind(organization_id)
    .fetch_optional(tx.connection())
    .await?
    .ok_or_else(|| WalletError::NotFound("no such organization".into()))?;
    Ok(())
}

/// Membership role snapshots supplied by a caller are never write authority.
async fn current_manager(
    tx: &mut crate::FinancialOp,
    org: Uuid,
    user: Uuid,
) -> Result<MembershipActor, WalletError> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM oxsum.memberships WHERE organization_id=$1 AND user_id=$2",
    )
    .bind(org)
    .bind(user)
    .fetch_optional(tx.connection())
    .await?;
    MembershipActor {
        user_id: user,
        role: Role::parse(&role.ok_or_else(|| {
            WalletError::Forbidden("current customer membership is required".into())
        })?)?,
    }
    .authorized()
}

/// The owners of an organization: what makes "the last owner" decidable.
async fn owner_count(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
) -> Result<i64, WalletError> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM oxsum.memberships \
         WHERE organization_id = $1 AND role = 'owner'",
    )
    .bind(organization_id)
    .fetch_one(tx.connection())
    .await?;
    Ok(count)
}

/// One membership, read on the caller's transaction with its row locked for update: the
/// decision a role change or a removal makes is made on this row.
async fn locked_member(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
    user_id: Uuid,
) -> Result<Option<Member>, WalletError> {
    let row = sqlx::query(
        "SELECT m.user_id, u.email, m.role, m.budget_limit_minor, m.team_id, m.created_at \
         FROM oxsum.memberships m JOIN oxsum.users u USING (user_id) \
         WHERE m.organization_id = $1 AND m.user_id = $2 FOR UPDATE OF m",
    )
    .bind(organization_id)
    .bind(user_id)
    .fetch_optional(tx.connection())
    .await?;
    row.as_ref().map(member_from_row).transpose()
}

/// Maps a row of the members projection to [`Member`].
fn member_from_row(row: &sqlx::postgres::PgRow) -> Result<Member, WalletError> {
    Ok(Member {
        user_id: row.try_get("user_id")?,
        email: row.try_get("email")?,
        role: Role::parse(&row.try_get::<String, _>("role")?)?,
        budget_limit_minor: row.try_get("budget_limit_minor")?,
        team_id: row.try_get("team_id")?,
        joined_at: row.try_get("created_at")?,
    })
}

fn not_a_member() -> WalletError {
    WalletError::NotFound("that user is not a member of this organization".into())
}

fn admin_on_owner(verb: &str) -> WalletError {
    WalletError::Forbidden(format!("an admin may not {verb} an owner"))
}

fn last_owner(verb: &str) -> WalletError {
    WalletError::Conflict(format!(
        "the last owner of an organization cannot be {verb}: transfer ownership first"
    ))
}

/// The tenant id of a fresh organization.
///
/// The organization's UUID without dashes: 32 lowercase hex characters, which the ledger's
/// tenant-id rule already accepts (`[a-z0-9_]{1,40}`, see `Wallet::open`), with no slug
/// collisions to resolve and nothing for a caller to choose or probe.
pub(crate) fn tenant_id_for(id: Uuid) -> String {
    id.simple().to_string()
}

/// Inserts the organization row. Runs on the caller's transaction: signup writes the user,
/// the organization, the owner membership and the first key together or not at all.
pub(crate) async fn insert(
    tx: &mut crate::FinancialOp,
    id: Uuid,
    name: &str,
    kind: Kind,
) -> Result<Organization, WalletError> {
    let tenant_id = tenant_id_for(id);
    let created_at: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO oxsum.organizations (organization_id, name, tenant_id, kind) \
         VALUES ($1, $2, $3, $4) RETURNING created_at",
    )
    .bind(id)
    .bind(name)
    .bind(&tenant_id)
    .bind(kind.as_str())
    .fetch_one(tx.connection())
    .await?;
    Ok(Organization {
        id,
        name: name.to_owned(),
        tenant_id,
        kind,
        created_at,
        // A fresh organization renders credits only; the display pair is a
        // billing-terms write, not a registration one.
        display_currency: None,
    })
}

/// Inserts a membership and returns when it was created.
///
/// The one insert path, shared by signup (which ignores the timestamp) and by
/// [`Db::provision_member`] (which answers with it). A duplicate membership is a conflict rather
/// than a storage failure, because the only way to reach it is naming an account that is
/// already in the organization.
pub(crate) async fn add_member(
    tx: &mut crate::FinancialOp,
    organization_id: Uuid,
    user_id: Uuid,
    role: Role,
) -> Result<OffsetDateTime, WalletError> {
    let created_at = sqlx::query_scalar(
        "INSERT INTO oxsum.memberships (organization_id, user_id, role) VALUES ($1, $2, $3) \
         RETURNING created_at",
    )
    .bind(organization_id)
    .bind(user_id)
    .bind(role.as_str())
    .fetch_one(tx.connection())
    .await
    .map_err(|e| {
        crate::keys::conflict_or_storage(
            e,
            "memberships_pkey",
            "that account is already a member of this organization",
        )
    })?;
    Ok(created_at)
}

/// Maps a row of the `organizations` projection to [`Organization`].
///
/// The projection is the identity columns plus the display pair; callers
/// joining `oxsum.organizations` select them under the plain names, and the
/// pair reads back through [`display_currency_pair`] — the same function
/// the admin row uses, so every `Organization` answers its display unit
/// identically.
pub(crate) fn organization_from_row(
    row: &sqlx::postgres::PgRow,
) -> Result<Organization, WalletError> {
    use sqlx::Row;
    Ok(Organization {
        id: row.try_get("organization_id")?,
        name: row.try_get("name")?,
        tenant_id: row.try_get("tenant_id")?,
        kind: Kind::parse(&row.try_get::<String, _>("kind")?)?,
        created_at: row.try_get("created_at")?,
        display_currency: display_currency_pair(
            row.try_get("display_currency")?,
            row.try_get("display_rate_per_credit")?,
        )?,
    })
}

/// A value in the database that this build does not understand: a schema/version mismatch,
/// not a caller error, so it surfaces as a storage failure and stays out of responses.
pub(crate) fn malformed(column: &str, value: &str) -> WalletError {
    WalletError::Storage(doubleentry::storage::postgres::PostgresError::Malformed(
        format!("{column} holds an unknown value: {value:?}"),
    ))
}
