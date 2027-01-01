//! Phase 10.3 against a real PostgreSQL: a company directory brings people in, changes their
//! roles through groups and takes them out (ADR-0068). Requests have the forms documented by
//! Microsoft Entra and Okta (docs/spec/scim.md).

mod common;

use common::oidc::*;
use common::{Harness, Res, harness};
use serde_json::{Value, json};

const PATCH_OP: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";

/// An organization with its administrator, its project and a directory.
struct Org {
    h: Harness,
    token: String,
    id: String,
    project: String,
    scim: String,
}

impl Org {
    async fn new(h: Harness, token: String, id: String, project: String, mappings: Value) -> Self {
        let scim = connect(&h, &token, &id, mappings).await;
        Self {
            h,
            token,
            id,
            project,
            scim,
        }
    }

    fn path(&self, rest: &str) -> String {
        format!("/admin/v1/organizations/{}{rest}", self.id)
    }

    /// The Admin API, as the administrator.
    async fn admin(&self, method: &str, rest: &str, body: Option<Value>) -> Res {
        let path = self.path(rest);
        self.h.call(method, &path, &self.token, &[], body).await
    }

    async fn member(&self, id: &str) -> Value {
        let r = self.admin("GET", &format!("/members/{id}"), None).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }

    async fn change_member(&self, id: &str, body: Value) -> Res {
        patch(
            &self.h,
            &self.token,
            &self.path(&format!("/members/{id}")),
            body,
        )
        .await
    }

    /// The directory calls.
    async fn scim(&self, method: &str, path: &str, body: Option<Value>) -> Res {
        let path = format!("/scim/v2{path}");
        let r = self.h.call(method, &path, &self.scim, &[], body).await;
        if r.status != 204 {
            assert_eq!(r.headers["content-type"], "application/scim+json");
        }
        r
    }

    async fn operations(&self, path: &str, operations: Value) -> Res {
        let body = json!({"schemas": [PATCH_OP], "Operations": operations});
        self.scim("PATCH", path, Some(body)).await
    }

    async fn person(&self, email: &str) -> String {
        let r = self.scim("POST", "/Users", Some(person(email))).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body["id"].as_str().unwrap().to_string()
    }

    async fn group(&self, name: &str, members: &[&str]) -> String {
        let members: Vec<Value> = members.iter().map(|m| json!({"value": m})).collect();
        let body = json!({"schemas": [GROUP], "displayName": name, "members": members});
        let r = self.scim("POST", "/Groups", Some(body)).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body["id"].as_str().unwrap().to_string()
    }

    async fn actions(&self, resource: &str) -> Vec<String> {
        let path = format!("/admin/v1/audit-events?organization_id={}", self.id);
        let r = self.h.call("GET", &path, &self.token, &[], None).await;
        let events = r.body["data"].as_array().unwrap();
        let mut actions: Vec<String> = events
            .iter()
            .filter(|e| e["resource"]["id"] == resource && e["actor"]["type"] == "directory")
            .map(|e| e["action"].as_str().unwrap().to_string())
            .collect();
        actions.reverse();
        actions
    }
}

fn person(email: &str) -> Value {
    json!({
        "schemas": [USER, "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User"],
        "externalId": format!("ext-{email}"), "userName": email, "active": true,
        "emails": [{"primary": true, "type": "work", "value": email}],
        "meta": {"resourceType": "User"},
        "name": {"formatted": "Ada Byron", "familyName": "Byron", "givenName": "Ada"},
        "roles": []
    })
}

/// Connects a directory and returns its token.
async fn connect(h: &Harness, token: &str, org: &str, mappings: Value) -> String {
    let path = format!("/admin/v1/organizations/{org}/directory");
    let body = json!({"display_name": "Entra", "group_role_mappings": mappings});
    let r = h.call("POST", &path, token, &[], Some(body)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["base_url"], "http://localhost:5173/scim/v2");
    let r = h
        .call("POST", &format!("{path}/tokens"), token, &[], None)
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    r.body["secret"].as_str().unwrap().to_string()
}

/// The organization of the setup, whose administrator is not in the directory.
async fn first_org(h: Harness, idp: &lgw_dev_oidc::DevOidc) -> Org {
    let (token, org, project, _) = prepared(&h, idp).await;
    let mappings = json!([
        {"group": "LGW Admins", "roles": ["org_admin"]},
        {"group": "LGW Dev", "projects": [{"project_id": project, "role": "project_member"}]},
        {"group": "LGW Audit", "roles": ["auditor"]},
    ]);
    Org::new(h, token, org, project, mappings).await
}

/// The exit criterion of the phase, as Entra does it: a person created and put in a group has
/// the expected role; deactivated, they lose sessions and tokens and cannot come back.
#[tokio::test]
async fn entra_brings_people_in_and_takes_them_out() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-ada", "ada@example.com", &[]),
    ])
    .await;
    let o = first_org(h, &idp).await;

    // "Test connection", then the search that comes before every creation.
    let r = o
        .scim("GET", "/Users?filter=userName+eq+%22no-such%22", None)
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        r.body,
        json!({"schemas": [LIST], "totalResults": 0, "startIndex": 1, "itemsPerPage": 0, "Resources": []})
    );
    let r = o
        .scim("POST", "/Users", Some(person("Ada@example.com")))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let ada = r.body["id"].as_str().unwrap().to_string();
    let location = format!("http://localhost:5173/scim/v2/Users/{ada}");
    assert_eq!(r.headers["location"], location.as_str());
    assert_eq!(r.body["meta"]["location"], location);
    assert_eq!(r.body["externalId"], "ext-Ada@example.com");
    let again = o
        .scim("POST", "/Users", Some(person("ada@example.com")))
        .await;
    assert_eq!(again.status, 409);
    assert_eq!(again.body["scimType"], "uniqueness");
    assert_eq!(again.body["status"], "409");
    for filter in [
        "userName+eq+%22ADA@example.com%22",
        "externalId+eq+%22ext-Ada@example.com%22",
        "emails%5Btype+eq+%22work%22%5D.value+eq+%22ada@example.com%22",
        "active+eq+true+and+emails+eq+%22ada@example.com%22",
    ] {
        let r = o
            .scim("GET", &format!("/Users?filter={filter}"), None)
            .await;
        assert_eq!(r.body["Resources"][0]["id"], json!(ada), "{filter}");
    }

    // In the organization, without roles until a group gives them.
    let m = o.member(&ada).await;
    assert_eq!(m["managed"], true);
    assert_eq!(m["roles"], json!([]));
    assert_eq!(m["display_name"], "Ada Byron");
    let find = "/Groups?excludedAttributes=members&filter=displayName+eq+%22lgw+dev%22";
    assert_eq!(o.scim("GET", find, None).await.body["totalResults"], 0);
    let r = o
        .scim(
            "POST",
            "/Groups",
            Some(json!({
                "schemas": [GROUP, "http://schemas.microsoft.com/2006/11/ResourceManagement/ADSCIM/2.0/Group"],
                "externalId": "g-1", "displayName": "LGW Dev", "meta": {"resourceType": "Group"}
            })),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.body["members"], json!([]));
    let dev = r.body["id"].as_str().unwrap().to_string();
    let r = o
        .operations(
            &format!("/Groups/{dev}"),
            json!([{"op": "Add", "path": "members", "value": [{"$ref": null, "value": ada}]}]),
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    let found = o.scim("GET", find, None).await;
    assert!(found.body["Resources"][0].get("members").is_none());
    let r = o.scim("GET", &format!("/Groups/{dev}"), None).await;
    assert_eq!(
        r.body["members"],
        json!([{"value": ada, "display": "Ada@example.com"}])
    );
    let m = o.member(&ada).await;
    assert_eq!(
        m["projects"],
        json!([{"project_id": o.project, "role": "project_member"}])
    );

    // The person logs in like everybody, and works.
    let session = login(&o.h, json!({"email": "ada@example.com"}))
        .await
        .unwrap();
    assert_eq!(me_id(&o.h, &session).await, ada);
    let r = write(
        &o.h,
        &session,
        "POST",
        "/admin/v1/me/access-tokens",
        Some(json!({"name": "ci"})),
    )
    .await;
    let token = r.body["secret"].as_str().unwrap().to_string();

    // Out: the text "False", which Entra sends unless told otherwise.
    let out = json!([{"op": "Replace", "path": "active", "value": "False"}]);
    let path = format!("/Users/{ada}");
    let r = o.operations(&path, out.clone()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["active"], false);
    assert_eq!(read(&o.h, &session, "/admin/v1/me").await.status, 401);
    let r = o.h.call("GET", "/admin/v1/me", &token, &[], None).await;
    assert_eq!(r.status, 401);
    let refused = login(&o.h, json!({"email": "ada@example.com"})).await;
    assert_eq!(refused, Err("member_deactivated".into()));
    assert_eq!(o.member(&ada).await["active"], false);
    let before = o.actions(&ada).await;
    assert_eq!(
        before,
        ["member.provisioned", "member.updated", "member.deactivated"]
    );
    o.operations(&path, out).await;
    assert_eq!(
        o.actions(&ada).await,
        before,
        "the same again changes nothing"
    );

    // Back, then gone for good: the member stays, out.
    let r = o
        .operations(
            &path,
            json!([{"op": "Replace", "path": "active", "value": "True"}]),
        )
        .await;
    assert_eq!(r.body["active"], true);
    assert!(
        login(&o.h, json!({"email": "ada@example.com"}))
            .await
            .is_ok()
    );
    assert_eq!(o.scim("DELETE", &path, None).await.status, 204);
    for method in ["GET", "DELETE"] {
        let r = o.scim(method, &path, None).await;
        assert_eq!(r.status, 404);
        assert_eq!(
            r.body["schemas"][0],
            "urn:ietf:params:scim:api:messages:2.0:Error"
        );
    }
    let m = o.member(&ada).await;
    assert_eq!(
        (&m["active"], &m["managed"]),
        (&json!(false), &json!(false))
    );
    let refused = login(&o.h, json!({"email": "ada@example.com"})).await;
    assert_eq!(refused, Err("member_deactivated".into()));
    let group = o.scim("GET", &format!("/Groups/{dev}"), None).await;
    assert_eq!(group.body["members"], json!([]));
    // Hired again: the same person, without the groups of before.
    assert_eq!(o.person("ada@example.com").await, ada);
    let m = o.member(&ada).await;
    assert_eq!(
        (&m["active"], &m["projects"]),
        (&json!(true), &json!([])),
        "{m}"
    );
}

/// The forms of Okta: whole resources with `PUT`, `PATCH` without a path, members by filter,
/// and no `DELETE` of people.
#[tokio::test]
async fn okta_updates_whole_resources_and_groups_change_roles() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![]).await;
    let o = first_org(h, &idp).await;
    let body = json!({
        "schemas": [USER], "userName": "bea@example.com",
        "name": {"givenName": "Bea", "familyName": "Rossi"},
        "emails": [{"primary": true, "value": "bea@example.com", "type": "work"}],
        "displayName": "Bea Rossi", "locale": "en-US", "externalId": "00ujl29u0le5T6Aj10h7",
        "groups": [], "password": "1mz050nq", "active": true
    });
    let r = o.scim("POST", "/Users", Some(body)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert!(!r.body.to_string().contains("1mz050nq"));
    let bea = r.body["id"].as_str().unwrap().to_string();
    let path = format!("/Users/{bea}");

    // It reads, changes and sends back the whole.
    let mut whole = o.scim("GET", &path, None).await.body;
    whole["name"]["familyName"] = json!("Bianchi");
    whole["displayName"] = json!("Bea Bianchi");
    whole["emails"][0]["value"] = json!("bea.bianchi@example.com");
    let r = o.scim("PUT", &path, Some(whole.clone())).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["name"]["familyName"], "Bianchi");
    let m = o.member(&bea).await;
    assert_eq!(m["display_name"], "Bea Bianchi");
    assert_eq!(m["email"], "bea.bianchi@example.com");

    let carlo = o.person("carlo@example.com").await;
    let dev = o.group("LGW Dev", &[&bea]).await;
    let audit = o.group("lgw audit", &[&bea, &carlo]).await;
    assert_eq!(o.member(&bea).await["roles"], json!(["auditor"]));
    let dev_path = format!("/Groups/{dev}");
    let r = o
        .operations(
            &dev_path,
            json!([
                {"op": "remove", "path": format!("members[value eq \"{bea}\"]")},
                {"op": "add", "path": "members", "value": [{"value": carlo, "display": "carlo@example.com"}]},
            ]),
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(o.member(&bea).await["projects"], json!([]));
    assert_eq!(
        o.member(&carlo).await["projects"][0]["role"],
        "project_member"
    );

    // Another name, another mapping; then the group goes, and what it gave with it.
    let r = o
        .operations(
            &dev_path,
            json!([{"op": "replace", "value": {"id": dev, "displayName": "Somebody"}}]),
        )
        .await;
    assert_eq!(r.status, 204);
    assert_eq!(o.member(&carlo).await["projects"], json!([]));
    let body = json!({"schemas": [GROUP], "id": dev, "displayName": "LGW Dev", "members": [{"value": bea}]});
    let r = o.scim("PUT", &dev_path, Some(body)).await;
    assert_eq!(r.body["members"][0]["value"], json!(bea), "{}", r.body);
    assert_eq!(
        o.member(&bea).await["projects"][0]["role"],
        "project_member"
    );
    assert_eq!(o.member(&carlo).await["projects"], json!([]));
    let r = o.scim("DELETE", &format!("/Groups/{audit}"), None).await;
    assert_eq!(r.status, 204);
    assert_eq!(o.member(&bea).await["roles"], json!([]));

    // A member nobody knows refuses the whole request, a duplicate name too.
    let r = o
        .operations(
            &dev_path,
            json!([
                {"op": "replace", "path": "displayName", "value": "Halfway"},
                {"op": "add", "path": "members", "value": [{"value": "usr_nobody"}]},
            ]),
        )
        .await;
    assert_eq!(
        (r.status.as_u16(), &r.body["scimType"]),
        (400, &json!("invalidValue"))
    );
    let r = o.scim("GET", &dev_path, None).await;
    assert_eq!(r.body["displayName"], "LGW Dev");
    let r = o
        .scim("POST", "/Groups", Some(json!({"displayName": "lgw DEV"})))
        .await;
    assert_eq!(r.status, 409);

    // Pages are stable and counted from one.
    let first = o.scim("GET", "/Users?startIndex=1&count=1", None).await;
    let second = o.scim("GET", "/Users?startIndex=2&count=1", None).await;
    assert_eq!(first.body["totalResults"], 2);
    assert_eq!(second.body["startIndex"], 2);
    assert_ne!(
        first.body["Resources"][0]["id"],
        second.body["Resources"][0]["id"]
    );

    // Out, also when the rest of the request is no good any more: an address of a domain that
    // is not ours, a name that somebody else has.
    whole["active"] = json!(false);
    whole["userName"] = json!("carlo@example.com");
    whole["emails"][0]["value"] = json!("bea@elsewhere.example");
    let r = o.scim("PUT", &path, Some(whole.clone())).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["active"]),
        (200, &json!(false)),
        "{}",
        r.body
    );
    assert_eq!(r.body["userName"], "bea@example.com");
    assert_eq!(o.member(&bea).await["active"], false);
    // Nobody comes back with that address.
    let back = json!([{"op": "replace", "value": {"active": true}}]);
    let r = o.operations(&path, back.clone()).await;
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(o.member(&bea).await["active"], false);
    let out = json!([{"op": "replace", "value": {"active": false}}]);
    let r = o.operations(&format!("/Users/{carlo}"), out).await;
    assert_eq!(r.body["active"], false);
    let r = o.operations(&format!("/Users/{carlo}"), back).await;
    assert_eq!(r.body["active"], true);
}

/// A token is good for one organization and for SCIM only, and a directory reaches only the
/// people in the domains of its organization.
#[tokio::test]
async fn a_directory_stays_in_its_organization() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![]).await;
    let o = first_org(h, &idp).await;
    let ada = o.person("ada@example.com").await;

    // Another organization, with its own domain and directory.
    let r =
        o.h.call(
            "POST",
            "/admin/v1/organizations",
            &o.token,
            &[],
            Some(json!({"name": "Other", "slug": "other"})),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let other = r.body["id"].as_str().unwrap().to_string();
    let other_path = format!("/admin/v1/organizations/{other}");
    let etag = o.h.etag(&other_path, &o.token).await;
    let r =
        o.h.call(
            "PUT",
            &format!("{other_path}/email-domains"),
            &o.token,
            &[("if-match", &etag)],
            Some(json!({"allowed_email_domains": ["other.example"]})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let theirs = connect(&o.h, &o.token, &other, json!([])).await;
    let call = async |method: &str, path: &str, token: &str, body: Option<Value>| {
        o.h.call(method, &format!("/scim/v2{path}"), token, &[], body)
            .await
    };
    for (method, path) in [
        ("GET", format!("/Users/{ada}")),
        ("DELETE", format!("/Users/{ada}")),
    ] {
        assert_eq!(call(method, &path, &theirs, None).await.status, 404);
    }
    assert_eq!(
        call("GET", "/Users", &theirs, None).await.body["totalResults"],
        0
    );
    let group = json!({"displayName": "Mine", "members": [{"value": ada}]});
    assert_eq!(
        call("POST", "/Groups", &theirs, Some(group)).await.status,
        400
    );
    let r = call("POST", "/Users", &theirs, Some(person("ada@example.com"))).await;
    assert_eq!(
        (r.status.as_u16(), &r.body["scimType"]),
        (400, &json!("invalidValue"))
    );
    assert_eq!(o.member(&ada).await["active"], true);

    // Somebody who also belongs elsewhere: the account is not for one directory to rename.
    sqlx::query("INSERT INTO organization_members (organization_id, user_id) VALUES ($1, $2)")
        .bind(&other)
        .bind(&ada)
        .execute(&o.h.state.pool)
        .await
        .unwrap();
    let r = o
        .operations(
            &format!("/Users/{ada}"),
            json!([
                {"op": "Replace", "path": "displayName", "value": "Renamed"},
                {"op": "Replace", "path": "emails[type eq \"work\"].value", "value": "new@example.com"},
            ]),
        )
        .await;
    assert_eq!(r.body["displayName"], "Renamed");
    let m = o.member(&ada).await;
    assert_eq!(
        (&m["display_name"], &m["email"]),
        (&json!("Ada Byron"), &json!("ada@example.com"))
    );

    // The tokens of one side are nothing on the other.
    for token in ["", "lgw_scim_wrong", o.token.as_str()] {
        let r = call("GET", "/Users", token, None).await;
        assert_eq!(r.status, 401);
        assert_eq!(r.headers["www-authenticate"], "Bearer");
        assert_eq!(r.body["status"], "401");
    }
    let r = o.h.call("GET", "/admin/v1/me", &o.scim, &[], None).await;
    assert_eq!(r.status, 401);

    // Two at most; revoked, one stops at once.
    let directory = o.admin("GET", "/directory", None).await;
    let first = directory.body["tokens"][0].clone();
    assert!(first["last_used_at"].is_string());
    assert!(!directory.body.to_string().contains(&o.scim));
    let second = o.admin("POST", "/directory/tokens", None).await;
    assert_eq!(second.status, 201);
    let r = o.admin("POST", "/directory/tokens", None).await;
    assert_eq!(r.body["code"], "too_many_tokens");
    let revoke = format!("/directory/tokens/{}", first["id"].as_str().unwrap());
    assert_eq!(o.admin("DELETE", &revoke, None).await.status, 204);
    assert_eq!(call("GET", "/Users", &o.scim, None).await.status, 401);
    let second = second.body["secret"].as_str().unwrap();

    // What is not understood is refused, never answered with everybody.
    for filter in [
        "userName+sw+%22a%22",
        "nickName+eq+%22a%22",
        "userName+eq+%22a%22+or+active+eq+true",
        "emails%5Bprimary+eq+true%5D.value+eq+%22a%22",
        "active+eq+%22maybe%22",
    ] {
        let r = call("GET", &format!("/Users?filter={filter}"), second, None).await;
        assert_eq!(
            (r.status.as_u16(), &r.body["scimType"]),
            (400, &json!("invalidFilter")),
            "{filter}"
        );
    }
    for (path, n) in [("/Schemas", 2), ("/ResourceTypes", 2)] {
        assert_eq!(
            call("GET", path, second, None).await.body["totalResults"],
            n
        );
    }
    let config = call("GET", "/ServiceProviderConfig", second, None).await;
    assert_eq!(config.body["patch"]["supported"], true);
    assert_eq!(call("POST", "/Bulk", second, None).await.status, 404);
    assert_eq!(call("DELETE", "/Users", second, None).await.status, 405);
}

/// The organization is never left without an administrator by a change of groups, always by an
/// exit; and then the installation administrator names another one.
#[tokio::test]
async fn the_last_administrator_leaves_only_by_leaving() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![
        user("sub-admin", "admin@example.com", &[]),
        user("sub-dora", "dora@example.com", &[]),
    ])
    .await;
    let o = first_org(h, &idp).await;
    let r = o.h.call("GET", "/admin/v1/me", &o.token, &[], None).await;
    let admin = r.body["id"].as_str().unwrap().to_string();
    let directory = o.admin("GET", "/directory", None).await;
    assert_eq!(directory.body["only_managed_administrators"], false);

    // The first synchronization: people arrive before their groups.
    assert_eq!(o.person("admin@example.com").await, admin);
    assert_eq!(o.member(&admin).await["roles"], json!(["org_admin"]));
    assert_eq!(
        o.actions(&admin).await,
        ["member.adopted", "member.last_admin_kept"]
    );
    let directory = o.admin("GET", "/directory", None).await;
    assert_eq!(directory.body["only_managed_administrators"], true);

    // By hand, only what no group gives.
    for body in [json!({"roles": ["auditor"]}), json!({"projects": []})] {
        assert_eq!(
            o.change_member(&admin, body).await.body["code"],
            "member_managed"
        );
    }
    let r = o
        .change_member(&admin, json!({"payload_reader": true}))
        .await;
    assert_eq!(r.body["payload_reader"], true, "{}", r.body);
    let r = o.change_member(&admin, json!({"active": false})).await;
    assert_eq!(r.body["code"], "last_org_admin");
    let bea = o.person("bea@example.com").await;
    let r = o.change_member(&bea, json!({"active": false})).await;
    assert_eq!(r.body["active"], false, "an urgent exit: {}", r.body);
    let r = o.change_member(&bea, json!({"active": true})).await;
    assert_eq!(r.body["code"], "member_managed");
    let path = o.path(&format!("/members/{bea}"));
    let etag = o.h.etag(&path, &o.token).await;
    let r =
        o.h.call("DELETE", &path, &o.token, &[("if-match", &etag)], None)
            .await;
    assert_eq!(r.body["code"], "member_managed");

    // Another administrator, from a group: the role kept for lack of one goes. The caller is
    // no longer an administrator, so the rest is read as the other one.
    let carlo = o.person("carlo@example.com").await;
    let admins = o.group("LGW Admins", &[&carlo]).await;
    let roles = async |id: &str| -> Vec<String> {
        sqlx::query_scalar(
            "SELECT role FROM memberships WHERE organization_id = $1 AND user_id = $2",
        )
        .bind(&o.id)
        .bind(id)
        .fetch_all(&o.h.state.pool)
        .await
        .unwrap()
    };
    assert_eq!(roles(&admin).await, Vec::<String>::new());
    assert_eq!(roles(&carlo).await, ["org_admin"]);
    assert_eq!(o.admin("GET", "/members", None).await.status, 403);

    // Out of the group, carlo keeps the role; out of the company, not.
    let r = o
        .operations(
            &format!("/Groups/{admins}"),
            json!([{"op": "Remove", "path": "members", "value": [{"value": carlo}]}]),
        )
        .await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(roles(&carlo).await, ["org_admin"]);
    let out = json!([{"op": "Replace", "path": "active", "value": false}]);
    let r = o.operations(&format!("/Users/{carlo}"), out).await;
    assert_eq!(r.body["active"], false, "{}", r.body);
    assert_eq!(roles(&carlo).await, Vec::<String>::new());

    // The way out: the installation administrator, who sees nothing else of the organization.
    let nominate = async |email: &str| {
        o.admin("POST", "/administrators", Some(json!({"email": email})))
            .await
    };
    assert_eq!(
        nominate("carlo@example.com").await.body["code"],
        "member_deactivated"
    );
    assert_eq!(
        nominate("admin@example.com").await.body["code"],
        "member_managed"
    );
    assert_eq!(
        nominate("eve@elsewhere.example").await.body["code"],
        "domain_not_allowed"
    );
    let r = nominate("Dora@example.com").await;
    assert_eq!(
        r.body,
        json!({"email": "dora@example.com", "outcome": "invited"})
    );
    let session = login(&o.h, json!({"email": "dora@example.com"}))
        .await
        .unwrap();
    let dora = me_id(&o.h, &session).await;
    assert_eq!(roles(&dora).await, ["org_admin"]);
    assert_eq!(
        nominate("dora@example.com").await.body["outcome"],
        "granted"
    );
    let members = read(&o.h, &session, &o.path("/members")).await;
    assert_eq!(members.status, 200);
    let r = write(
        &o.h,
        &session,
        "POST",
        &o.path("/administrators"),
        Some(json!({"email": "dora@example.com"})),
    )
    .await;
    assert_eq!(r.status, 403, "only the installation administrator");
}

/// New mappings change the roles at once; without the directory people stay, by hand.
#[tokio::test]
async fn mappings_apply_at_once_and_disconnecting_gives_people_back() {
    let Some(h) = harness().await else { return };
    let idp = dev_oidc(vec![]).await;
    let o = first_org(h, &idp).await;
    let ada = o.person("ada@example.com").await;
    o.group("Everybody", &[&ada]).await;
    assert_eq!(o.member(&ada).await["roles"], json!([]));
    let groups = o.admin("GET", "/directory/groups", None).await;
    let mut group = groups.body["data"][0].clone();
    group["id"] = json!("-");
    assert_eq!(
        group,
        json!({"id": "-", "display_name": "Everybody", "members": 1, "mapped": false})
    );

    let directory = o.path("/directory");
    let change = async |mappings: Value| {
        let body = json!({"group_role_mappings": mappings});
        patch(&o.h, &o.token, &directory, body).await
    };
    let gives = json!([{"group": "everybody", "roles": ["auditor"],
        "projects": [{"project_id": o.project, "role": "project_viewer"}]}]);
    let r = change(gives.clone()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.body["people"], json!({"active": 1, "deactivated": 0}));
    let m = o.member(&ada).await;
    assert_eq!(m["roles"], json!(["auditor"]));
    assert_eq!(m["projects"][0]["role"], "project_viewer");
    for bad in [
        json!([{"group": "a"}, {"group": "A"}]),
        json!([{"group": " "}]),
        json!([{"group": "a", "roles": ["king"]}]),
        json!([{"group": "a", "projects": [{"project_id": "prj_x", "role": "project_viewer"}]}]),
    ] {
        assert_eq!(change(bad.clone()).await.status, 400, "{bad}");
    }
    assert_eq!(change(json!([])).await.status, 200);
    assert_eq!(o.member(&ada).await["roles"], json!([]));
    assert_eq!(change(gives).await.status, 200);

    let r = o
        .admin(
            "POST",
            "/directory",
            Some(json!({"display_name": "Another"})),
        )
        .await;
    assert_eq!(r.body["code"], "directory_exists");
    let etag = o.h.etag(&directory, &o.token).await;
    let r =
        o.h.call("DELETE", &directory, &o.token, &[("if-match", &etag)], None)
            .await;
    assert_eq!(r.status, 204, "{}", r.body);
    assert_eq!(o.scim("GET", "/Users", None).await.status, 401);
    assert_eq!(o.admin("GET", "/directory", None).await.status, 404);
    let m = o.member(&ada).await;
    assert_eq!(
        (&m["managed"], &m["active"], &m["roles"]),
        (&json!(false), &json!(true), &json!(["auditor"]))
    );
    let r = o.change_member(&ada, json!({"roles": []})).await;
    assert_eq!(r.status, 200, "{}", r.body);
}
