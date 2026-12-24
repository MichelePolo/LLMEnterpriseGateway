//! The DNS of the sentinel (docs/spec/lgw.md, "La sentinella"): every name gets an
//! address of its own, `AAAA` and the other types get no records, nothing goes out.

use std::net::Ipv4Addr;

const A: u16 = 1;
const IN: u16 = 1;
const NOERROR: u16 = 0;
const FORMERR: u16 = 1;
const SERVFAIL: u16 = 2;
const NOTIMP: u16 = 4;
const REFUSED: u16 = 5;
/// Seconds a client may keep an answer: short, the proof lasts as long as the tests.
const TTL: u32 = 30;

/// What the sentinel learns from a query and has to answer.
pub trait Resolver {
    /// The address of `name`, giving it one if new; `None` when none is left.
    fn resolve(&mut self, name: &str) -> Option<Ipv4Addr>;
    /// A name the application asked for, `A` or `AAAA`.
    fn asked(&mut self, name: &str);
}

/// The answer to one DNS message, or `None` for what does not deserve one (an answer, a
/// message too short to have an id).
pub fn answer(query: &[u8], resolver: &mut dyn Resolver) -> Option<Vec<u8>> {
    if query.len() < 12 {
        return None;
    }
    let id = [query[0], query[1]];
    let flags = u16::from_be_bytes([query[2], query[3]]);
    if flags & 0x8000 != 0 {
        return None;
    }
    let opcode = (flags >> 11) & 0x0f;
    let base = 0x8000 | (opcode << 11) | 0x0400 | (flags & 0x0100) | 0x0080;
    let bare = |rcode: u16| {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&id);
        out.extend_from_slice(&(base | rcode).to_be_bytes());
        out.extend_from_slice(&[0; 8]);
        out
    };
    if opcode != 0 {
        return Some(bare(NOTIMP));
    }
    if u16::from_be_bytes([query[4], query[5]]) != 1 {
        return Some(bare(FORMERR));
    }
    let Some((name, end)) = question_name(query) else {
        return Some(bare(FORMERR));
    };
    let Some(fixed) = query.get(end..end + 4) else {
        return Some(bare(FORMERR));
    };
    let qtype = u16::from_be_bytes([fixed[0], fixed[1]]);
    let qclass = u16::from_be_bytes([fixed[2], fixed[3]]);
    let question = &query[12..end + 4];

    let (rcode, address) = if name.is_empty() || qclass != IN {
        (NOERROR, None)
    } else {
        if qtype == A || qtype == 28 {
            resolver.asked(&name);
        }
        // A name the report could not carry gets no address: no connection can go to it.
        let reportable = super::wire::host_name(name.as_bytes()).as_deref() == Some(name.as_str());
        match (qtype == A && reportable).then(|| resolver.resolve(&name)) {
            _ if !reportable => (REFUSED, None),
            Some(None) => (SERVFAIL, None),
            Some(Some(ip)) => (NOERROR, Some(ip)),
            None => (NOERROR, None),
        }
    };
    let mut out = Vec::with_capacity(question.len() + 28);
    out.extend_from_slice(&id);
    out.extend_from_slice(&(base | rcode).to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&u16::from(address.is_some()).to_be_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(question);
    if let Some(ip) = address {
        // The name as a pointer to the question, at offset 12.
        out.extend_from_slice(&[0xc0, 0x0c]);
        out.extend_from_slice(&A.to_be_bytes());
        out.extend_from_slice(&IN.to_be_bytes());
        out.extend_from_slice(&TTL.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&ip.octets());
    }
    Some(out)
}

/// The name of the question, lowercase and without the final dot, and where its type
/// starts. A query has no compression in its question.
fn question_name(query: &[u8]) -> Option<(String, usize)> {
    let mut at = 12;
    let mut name = Vec::new();
    loop {
        let len = usize::from(*query.get(at)?);
        at += 1;
        if len == 0 {
            break;
        }
        if len > 63 || name.len() + len + 1 > 255 {
            return None;
        }
        if !name.is_empty() {
            name.push(b'.');
        }
        name.extend_from_slice(query.get(at..at + len)?);
        at += len;
    }
    Some((String::from_utf8_lossy(&name).to_ascii_lowercase(), at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Table {
        given: BTreeMap<String, Ipv4Addr>,
        asked: Vec<String>,
        full: bool,
    }

    impl Resolver for Table {
        fn resolve(&mut self, name: &str) -> Option<Ipv4Addr> {
            if self.full {
                return None;
            }
            let next = Ipv4Addr::new(10, 213, 24, 1 + self.given.len() as u8);
            Some(*self.given.entry(name.to_string()).or_insert(next))
        }
        fn asked(&mut self, name: &str) {
            self.asked.push(name.to_string());
        }
    }

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut q = vec![0xab, 0xcd, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 1];
        for label in name.split('.').filter(|l| !l.is_empty()) {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&IN.to_be_bytes());
        // An EDNS record in the additional section, which the answer drops.
        q.extend_from_slice(&[0, 0, 41, 0x04, 0xd0, 0, 0, 0, 0, 0, 0]);
        q
    }

    #[test]
    fn every_name_gets_an_address_of_its_own() {
        let mut table = Table::default();
        let a = answer(&query("API.openai.com.", A), &mut table).unwrap();
        assert_eq!(&a[0..2], &[0xab, 0xcd], "same id");
        assert_eq!(
            u16::from_be_bytes([a[2], a[3]]) & 0x800f,
            0x8000,
            "answer, NOERROR"
        );
        assert_eq!(&a[4..8], &[0, 1, 0, 1], "one question, one answer");
        assert_eq!(&a[a.len() - 4..], &[10, 213, 24, 1]);
        let b = answer(&query("telemetry.example.org", A), &mut table).unwrap();
        assert_eq!(&b[b.len() - 4..], &[10, 213, 24, 2]);
        let again = answer(&query("api.openai.com", A), &mut table).unwrap();
        assert_eq!(&again[again.len() - 4..], &[10, 213, 24, 1], "stable");
        assert_eq!(
            table.asked,
            ["api.openai.com", "telemetry.example.org", "api.openai.com"]
        );
    }

    #[test]
    fn a_name_the_report_cannot_carry_gets_no_address() {
        let mut table = Table::default();
        let a = answer(&query("bad*name.example", A), &mut table).unwrap();
        assert_eq!(u16::from_be_bytes([a[2], a[3]]) & 0x000f, REFUSED);
        assert_eq!(&a[4..8], &[0, 1, 0, 0], "no address");
        assert!(table.given.is_empty());
        assert_eq!(
            table.asked,
            ["bad*name.example"],
            "the relay still hears of it"
        );
    }

    #[test]
    fn other_types_get_no_records_but_the_name_counts() {
        let mut table = Table::default();
        let a = answer(&query("api.openai.com", 28), &mut table).unwrap();
        assert_eq!(
            &a[4..8],
            &[0, 1, 0, 0],
            "AAAA: no answer, the network is IPv4"
        );
        assert_eq!(u16::from_be_bytes([a[2], a[3]]) & 0x000f, NOERROR);
        let https = answer(&query("api.openai.com", 65), &mut table).unwrap();
        assert_eq!(&https[4..8], &[0, 1, 0, 0]);
        assert_eq!(
            table.asked,
            ["api.openai.com"],
            "only A and AAAA are names asked for"
        );
        assert!(table.given.is_empty());
    }

    #[test]
    fn a_full_table_and_a_broken_query_say_so() {
        let mut table = Table {
            full: true,
            ..Table::default()
        };
        let a = answer(&query("one-more.example", A), &mut table).unwrap();
        assert_eq!(u16::from_be_bytes([a[2], a[3]]) & 0x000f, SERVFAIL);
        let mut broken = query("x.example", A);
        broken.truncate(16);
        let b = answer(&broken, &mut Table::default()).unwrap();
        assert_eq!(u16::from_be_bytes([b[2], b[3]]) & 0x000f, FORMERR);
        let mut response = query("x.example", A);
        response[2] |= 0x80;
        assert_eq!(answer(&response, &mut Table::default()), None);
        assert_eq!(answer(&[1, 2, 3], &mut Table::default()), None);
    }
}
