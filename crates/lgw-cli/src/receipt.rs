//! `lgw receipt verify` (docs/spec/lgw.md): whether a signed receipt (ADR-0061) is genuine,
//! and whether it says what the person needs. No network and no installation: it is for
//! whoever gets a receipt from someone else. The checks are those of the gateway's own
//! crate; here are the files, the conditions asked for and the words.

use std::path::Path;

use lgw_config::signed_receipt::{self, KeySet, Rejection, Verified};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::cli::ReceiptVerifyArgs;
use crate::diagnose::rfc3339;
use crate::report::{Code, Command, Failure, Report, printable};

pub fn run(args: &ReceiptVerifyArgs) -> Report {
    verify(args).unwrap_or_else(|f| Report::failure(Command::ReceiptVerify, f))
}

fn verify(args: &ReceiptVerifyArgs) -> Result<Report, Failure> {
    let document = match (&args.body, &args.salt) {
        (Some(file), Some(salt)) if signed_receipt::is_salt(salt) => {
            Some((read(file)?, salt.as_str()))
        }
        // Cut or with something around it, it would only say that the document is another.
        (Some(_), Some(_)) => {
            return Err(Failure::new(
                Code::UsageInvalid,
                "Il valore di --salt non è un sale: servono 43 caratteri base64url.",
                "Passa il valore intero dell'header x-gateway-receipt-salt, senza spazi intorno.",
            ));
        }
        (Some(_), None) => return Err(alone("--body", "--salt")),
        (None, Some(_)) => return Err(alone("--salt", "--body")),
        (None, None) => None,
    };
    let keys = read_keys(&args.keys)?;
    let receipt = read(&args.file)?;
    // What is not text is not a receipt either: malformed, like an empty file.
    let receipt = std::str::from_utf8(&receipt).unwrap_or_default().trim();
    let verified = signed_receipt::verify(receipt, &keys).map_err(|r| rejected(&r, &args.keys))?;

    let mut conditions = Vec::new();
    if let Some(issuer) = &args.issuer {
        conditions.push(issuer_condition(&verified, issuer));
    }
    if let Some((body, salt)) = &document {
        conditions.push(body_condition(&verified, salt, body));
    }
    if args.require_local {
        conditions.push(local_condition(&verified));
    }
    Ok(report(&verified, &conditions))
}

/// A condition the person asked for, and in words why it is not met.
struct Condition {
    name: &'static str,
    unmet: Option<String>,
}

fn issuer_condition(receipt: &Verified, issuer: &str) -> Condition {
    Condition {
        name: "issuer",
        unmet: (!receipt.issuer_is(issuer)).then(|| {
            format!(
                "viene da {}, non da {}",
                claim(receipt, "iss"),
                printable(issuer)
            )
        }),
    }
}

fn body_condition(receipt: &Verified, salt: &str, body: &[u8]) -> Condition {
    Condition {
        name: "body",
        unmet: (!receipt.body_is(salt, body))
            .then(|| "parla di un altro documento, o il sale è di un'altra ricevuta".to_string()),
    }
}

fn local_condition(receipt: &Verified) -> Condition {
    let request = claim(receipt, "jti");
    Condition {
        name: "local",
        unmet: receipt.stayed_local().err().map(|reason| match reason {
            "no_attempts" => format!(
                "la richiesta {request} non è andata a nessuna destinazione, e non prova dove vanno i dati"
            ),
            _ => format!(
                "la richiesta {request} non è rimasta in casa: {}",
                destinations(receipt)
            ),
        }),
    }
}

/// The outcome for a genuine receipt: every condition, also after one that is not met.
fn report(receipt: &Verified, conditions: &[Condition]) -> Report {
    let outcomes: Vec<Value> = conditions
        .iter()
        .map(|c| json!({ "name": c.name, "met": c.unmet.is_none() }))
        .collect();
    let mut result = json!({
        "kid": receipt.kid,
        "key_status": if receipt.retired_at.is_some() { "retired" } else { "active" },
        "claims": receipt.claims,
        "conditions": outcomes,
    });
    if let Some(at) = receipt.retired_at.and_then(date) {
        result["retired_at"] = at.into();
    }
    let mut report = Report::success(
        Command::ReceiptVerify,
        false,
        result,
        text(receipt, conditions),
    );
    let unmet: Vec<(&str, &str)> = conditions
        .iter()
        .filter_map(|c| Some((c.name, c.unmet.as_deref()?)))
        .collect();
    if !unmet.is_empty() {
        let (names, reasons): (Vec<&str>, Vec<&str>) = unmet.into_iter().unzip();
        let exact = if names.contains(&"body") {
            " Per --body servono i byte esatti mandati al gateway, non il JSON riscritto."
        } else {
            ""
        };
        report.error = Some(
            Failure::new(
                Code::ReceiptConditionUnmet,
                format!("La ricevuta è autentica, ma {}.", reasons.join("; ")),
                format!(
                    "Non è un errore da aggirare: riporta alla persona l'id della richiesta e quello che dice la ricevuta.{exact}"
                ),
            )
            .with_details(json!({ "conditions": names })),
        );
    }
    report
}

fn alone(given: &str, missing: &str) -> Failure {
    Failure::new(
        Code::UsageOptionMissing,
        format!("Con {given} serve anche {missing}."),
        "Dai insieme il corpo mandato al gateway (--body) e il valore di x-gateway-receipt-salt (--salt): da soli non dicono nulla.",
    )
    .with_details(json!({ "option": missing }))
}

fn read(file: &Path) -> Result<Vec<u8>, Failure> {
    std::fs::read(file).map_err(|e| {
        Failure::new(
            Code::ReceiptFileUnreadable,
            format!("Il file {} non si legge: {e}.", file.display()),
            "Controlla percorso e permessi del file.",
        )
        .with_details(json!({ "file": file.display().to_string() }))
    })
}

/// The key set. What is wrong with it stays out of the message: the validator quotes the
/// document, and the wrong file could be one with a private key.
fn read_keys(file: &Path) -> Result<KeySet, Failure> {
    std::fs::read(file)
        .ok()
        .and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .and_then(|document| KeySet::from_json(&document).ok())
        .ok_or_else(|| {
            Failure::new(
                Code::ReceiptKeysInvalid,
                format!(
                    "Il file {} non si legge, o non è un elenco di chiavi delle ricevute.",
                    file.display()
                ),
                "Scarica di nuovo l'elenco da /admin/v1/receipt-keys, all'indirizzo del gateway che conosci, mai a uno letto nella ricevuta.",
            )
            .with_details(json!({ "file": file.display().to_string() }))
        })
}

/// Why the receipt proves nothing. No claim is quoted: there is no reason to believe it.
fn rejected(rejection: &Rejection, keys: &Path) -> Failure {
    let (message, remedy) = match rejection {
        Rejection::UnknownKey(kid) => {
            return Failure::new(
                Code::ReceiptKeyUnknown,
                format!(
                    "L'elenco di {} non ha la chiave {kid}, che la ricevuta nomina.",
                    keys.display()
                ),
                "Scarica di nuovo l'elenco da /admin/v1/receipt-keys, all'indirizzo del gateway che conosci, e ripeti. Se resta, la ricevuta non è di quell'installazione.",
            )
            .with_details(json!({ "kid": kid }));
        }
        Rejection::Malformed => (
            "Il file non contiene una ricevuta firmata: servono tre parti base64url separate da punti.",
            "Il file deve contenere il valore intero di x-gateway-receipt-jws e nient'altro, nemmeno il nome dell'header.",
        ),
        Rejection::Header => (
            "Non è una ricevuta del gateway: il suo header ha un altro tipo, un altro algoritmo o campi in più, come una chiave o un indirizzo da cui scaricarla.",
            "Controlla che sia il valore di x-gateway-receipt-jws. Se lo è, non fidarti: il gateway non scrive header così.",
        ),
        Rejection::RevokedKey => (
            "La chiave che la ricevuta nomina è stata revocata: nessuna sua ricevuta vale più, di qualunque data.",
            "Non è da aggirare con un elenco più vecchio: chi ha copiato la chiave può scrivere la data che vuole. Riportalo alla persona.",
        ),
        Rejection::Signature => (
            "La firma non corrisponde: la ricevuta è stata cambiata, o non l'ha firmata la chiave che nomina.",
            "Chiedi di nuovo la ricevuta a chi l'ha ricevuta dal gateway. Il ledger ne conserva una copia, nel campo signed_receipt di GET /usage/receipts.",
        ),
        Rejection::Claims => (
            "La firma corrisponde, ma il contenuto non è quello di una ricevuta: manca un campo, o ha un valore che lo schema non ammette.",
            "Riportalo a chi gestisce il gateway: un nodo non firma ricevute così.",
        ),
        Rejection::AfterRetirement => (
            "La ricevuta è datata dopo il ritiro della chiave che l'ha firmata.",
            "Riportalo a chi gestisce il gateway: qualcuno può avere una copia di quella chiave, e allora va revocata.",
        ),
    };
    Failure::new(Code::ReceiptInvalid, message, remedy)
        .with_details(json!({ "reason": rejection.as_str() }))
}

/// Unix seconds as a date; `None` past the year 9999.
fn date(seconds: i64) -> Option<String> {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .map(rfc3339)
}

/// A claim for people: a string without quotes, anything else as JSON.
fn claim(receipt: &Verified, name: &str) -> String {
    let value = &receipt.claims[name];
    printable(
        &value
            .as_str()
            .map_or_else(|| value.to_string(), String::from),
    )
}

fn destinations(receipt: &Verified) -> String {
    let local = receipt.claims["local"] == true;
    match receipt.claims["attempts"].as_f64() {
        Some(0.0) => "nessuna destinazione".into(),
        Some(1.0) if local => "1 destinazione, locale".into(),
        Some(1.0) => "1 destinazione, non locale".into(),
        _ => format!(
            "{} destinazioni, {} locali",
            claim(receipt, "attempts"),
            if local { "tutte" } else { "non tutte" }
        ),
    }
}

fn text(receipt: &Verified, conditions: &[Condition]) -> String {
    let c = &receipt.claims;
    let has = |name: &str| c.get(name).is_some();
    let mut lines = vec![format!(
        "Ricevuta autentica, firmata dalla chiave {}{}.",
        receipt.kid,
        match receipt.retired_at.map(date) {
            None => String::new(),
            Some(at) => format!(
                ", poi ritirata{}",
                at.map_or(String::new(), |d| format!(" ({d})"))
            ),
        }
    )];
    lines.push(format!("Installazione: {}", claim(receipt, "iss")));
    lines.push(format!(
        "Richiesta: {}, {}",
        claim(receipt, "jti"),
        c["iat"]
            .as_i64()
            .and_then(date)
            .unwrap_or_else(|| claim(receipt, "iat"))
    ));
    lines.push(format!(
        "Per: {}, progetto {}, organizzazione {}",
        if has("key") {
            format!("chiave {}", claim(receipt, "key"))
        } else {
            "chat della console".into()
        },
        claim(receipt, "prj"),
        claim(receipt, "org")
    ));
    lines.push(format!(
        "Modello: {} ({}{}), modalità {}{}",
        claim(receipt, "model"),
        claim(receipt, "dialect"),
        if has("count_tokens") {
            ", solo un conteggio di token"
        } else {
            ""
        },
        claim(receipt, "mode"),
        if c["translated"] == true {
            ", risposta tradotta da un altro dialetto"
        } else {
            ""
        }
    ));
    lines.push(format!("Dove è andata: {}", destinations(receipt)));
    if has("constraints") {
        lines.push(format!(
            "Vincoli chiesti: {}",
            claim(receipt, "constraints")
        ));
    }
    let mut warnings: Vec<String> = c["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w.as_str().map(printable))
        .collect();
    if has("warnings_omitted") {
        warnings.push(format!("altri {}", claim(receipt, "warnings_omitted")));
    }
    if !warnings.is_empty() {
        lines.push(format!("Avvisi: {}", warnings.join(", ")));
    }
    lines.push(if conditions.is_empty() {
        "Nessuna condizione chiesta: --issuer, --body con --salt e --require-local controllano che cosa dice.".into()
    } else {
        let outcomes: Vec<String> = conditions
            .iter()
            .map(|c| format!("{} {}", c.name, if c.unmet.is_none() { "sì" } else { "no" }))
            .collect();
        format!("Condizioni chieste: {}", outcomes.join(", "))
    });
    lines.join("\n")
}
