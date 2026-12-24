//! The images `lgw` installs, pinned by digest (ADR-0045).
//!
//! - Ours come from the build: the release job compiles `lgw` with `LGW_CONTROL_PLANE_IMAGE`
//!   and `LGW_GATEWAY_IMAGE` set to the references it has just published. A build without
//!   them is a development build, which can check and call the API but not install.
//! - The third-party ones are in deploy/images/third-party.json, read at compile time.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

use crate::report::{Code, Command, Failure, LGW_VERSION, Report};

const THIRD_PARTY: &str = include_str!("../../../deploy/images/third-party.json");
/// The order of the third-party images in the output.
const THIRD_PARTY_ORDER: &[&str] = &["bifrost", "caddy", "postgres", "valkey"];

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub name: &'static str,
    pub reference: String,
}

#[derive(Deserialize)]
struct ThirdParty {
    images: BTreeMap<String, Pinned>,
}

#[derive(Deserialize)]
struct Pinned {
    image: String,
    tag: String,
    digest: String,
}

/// `name[:tag]@sha256:<64 hex>`: the form the output schema asks for.
pub fn is_pinned(reference: &str) -> bool {
    let Some((name, digest)) = reference.rsplit_once('@') else {
        return false;
    };
    let Some(hex) = digest.strip_prefix("sha256:") else {
        return false;
    };
    !name.is_empty()
        && !name.contains(char::is_whitespace)
        && hex.len() == 64
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Control plane and gateway of this build, if it is a release build.
pub fn ours() -> Option<[Image; 2]> {
    ours_from(
        option_env!("LGW_CONTROL_PLANE_IMAGE"),
        option_env!("LGW_GATEWAY_IMAGE"),
    )
}

fn ours_from(control_plane: Option<&str>, gateway: Option<&str>) -> Option<[Image; 2]> {
    let (cp, gw) = (control_plane?, gateway?);
    if !is_pinned(cp) || !is_pinned(gw) {
        return None;
    }
    Some([
        Image {
            name: "control-plane",
            reference: cp.to_string(),
        },
        Image {
            name: "gateway",
            reference: gw.to_string(),
        },
    ])
}

pub fn third_party() -> Vec<Image> {
    THIRD_PARTY_ORDER.iter().map(|&name| pinned(name)).collect()
}

/// The minimal image where `lgw confine` runs its sentinel: not part of an installation.
pub fn sentinel() -> Image {
    pinned("sentinel")
}

fn pinned(name: &'static str) -> Image {
    let file: ThirdParty = serde_json::from_str(THIRD_PARTY).expect("third-party.json is valid");
    let p = &file.images[name];
    Image {
        name,
        reference: format!("{}:{}@{}", p.image, p.tag, p.digest),
    }
}

/// Why a development build cannot do what needs our images.
pub fn development_build() -> Failure {
    Failure::new(
        Code::InternalError,
        "Questo lgw è una build di sviluppo: non sa quali immagini di control-plane e gateway installare.",
        "Usa il lgw di una release, oppure compilalo con LGW_CONTROL_PLANE_IMAGE e LGW_GATEWAY_IMAGE fissate per digest.",
    )
}

/// `lgw version`: this `lgw` and the images it installs. A development build lists only
/// the third-party images, and says so.
pub fn version() -> Report {
    let ours = ours();
    let images: Vec<Image> = ours
        .clone()
        .into_iter()
        .flatten()
        .chain(third_party())
        .collect();
    let list: Vec<Value> = images
        .iter()
        .map(|i| json!({ "name": i.name, "ref": i.reference }))
        .collect();
    let mut text = format!("lgw {LGW_VERSION}\n");
    if ours.is_none() {
        text.push_str("build di sviluppo: senza le immagini di control-plane e gateway\n");
    }
    text.push_str("immagini:\n");
    for i in &images {
        text.push_str(&format!("  {:<14} {}\n", i.name, i.reference));
    }
    Report::success(
        Command::Version,
        false,
        json!({ "lgw": LGW_VERSION, "images": list }),
        text,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn a_reference_is_pinned_only_by_a_full_digest() {
        assert!(is_pinned(&format!("ghcr.io/o/r/gateway@{DIGEST}")));
        assert!(is_pinned(&format!("docker.io/library/caddy:2.11@{DIGEST}")));
        assert!(!is_pinned("ghcr.io/o/r/gateway:0.2.0"));
        assert!(!is_pinned(&format!("@{DIGEST}")));
        assert!(!is_pinned("ghcr.io/o/r/gateway@sha256:0123"));
        assert!(!is_pinned(&format!(
            "ghcr.io/o/r/gateway@{}",
            DIGEST.to_uppercase()
        )));
    }

    #[test]
    fn the_third_party_images_are_the_pinned_ones() {
        let images = third_party();
        let names: Vec<&str> = images.iter().map(|i| i.name).collect();
        assert_eq!(names, ["bifrost", "caddy", "postgres", "valkey"]);
        assert!(images.iter().all(|i| is_pinned(&i.reference)), "{images:?}");
        assert!(
            is_pinned(&sentinel().reference),
            "the sentinel's image is pinned too"
        );
    }

    #[test]
    fn our_images_come_only_pinned_from_the_build() {
        let cp = format!("ghcr.io/o/r/control-plane@{DIGEST}");
        let gw = format!("ghcr.io/o/r/gateway@{DIGEST}");
        let both = ours_from(Some(&cp), Some(&gw)).unwrap();
        assert_eq!(both[0].name, "control-plane");
        assert_eq!(both[1].reference, gw);
        assert_eq!(ours_from(Some(&cp), None), None);
        assert_eq!(
            ours_from(Some("ghcr.io/o/r/control-plane:0.2.0"), Some(&gw)),
            None
        );
    }
}
