//! Phase D2 — Refus de push au format Git natif (`report-status`) 🛡️
//!
//! Quand une poussée vise une branche protégée, on répond **comme un hook
//! pre-receive** : HTTP 200 `application/x-git-receive-pack-result` contenant
//! `unpack ok` puis une ligne `ng <ref> <motif>` **par ref du lot** (push
//! atomique : les refs non protégées sont annulées avec un motif explicite).
//!
//! ## Pièges du protocole (couverts par les tests)
//! - capabilities `report-status` **ou** `report-status-v2` (mêmes lignes
//!   `unpack` / `ng` ; la v2 n'ajoute que des lignes `option` facultatives) ;
//! - `side-band-64k` / `side-band` : **tout** le flux est encapsulé — messages
//!   humains sur le canal `0x02` (affichés `remote: …`), rapport complet
//!   (`unpack ok`, `ng …`, flush `0000`) sur le canal `0x01`, puis un flush
//!   final `0000` hors bande ;
//! - longueur pkt-line = 4 octets hex + charge utile (comptée **en octets**,
//!   les emojis UTF-8 comptent plusieurs octets).

/// Taille maximale d'une pkt-line (spécification Git).
const MAX_PKT_LEN: usize = 65_520;
/// Taille maximale d'un paquet en `side-band` historique.
const MAX_SIDEBAND_SMALL: usize = 1_000;

/// Capabilities annoncées par le client sur la première ligne de commande.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientCapabilities {
    /// `report-status` ou `report-status-v2`.
    pub report_status: bool,
    pub side_band_64k: bool,
    pub side_band: bool,
}

/// Extrait les capabilities de la première pkt-line (`… ref\0cap1 cap2\n`).
pub fn parse_capabilities(buf: &[u8]) -> ClientCapabilities {
    let mut caps = ClientCapabilities::default();
    if buf.len() < 4 {
        return caps;
    }
    let Some(len) = std::str::from_utf8(&buf[..4]).ok().and_then(|h| usize::from_str_radix(h, 16).ok()) else {
        return caps;
    };
    if len < 4 || len > buf.len() {
        return caps;
    }
    let line = &buf[4..len];
    let Some(nul) = line.iter().position(|b| *b == 0) else { return caps };
    let list = String::from_utf8_lossy(&line[nul + 1..]);
    for cap in list.split_whitespace() {
        match cap {
            "report-status" | "report-status-v2" => caps.report_status = true,
            "side-band-64k" => caps.side_band_64k = true,
            "side-band" => caps.side_band = true,
            _ => {}
        }
    }
    caps
}

/// Encode une pkt-line : 4 hex (longueur totale en octets) + charge utile.
pub fn pkt_line(payload: &[u8]) -> Vec<u8> {
    let mut out = format!("{:04x}", payload.len() + 4).into_bytes();
    out.extend_from_slice(payload);
    out
}

/// Une ligne `ng` ne doit contenir ni retour à la ligne ni NUL.
fn one_line(s: &str) -> String {
    s.replace(['\n', '\r', '\0'], " ")
}

/// Statut d'une ref du lot dans le rapport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefStatus {
    pub ref_name: String,
    /// Motif court affiché par Git entre parenthèses.
    pub reason: String,
}

/// Construit la réponse de refus.
///
/// - `statuses` : une entrée **par ref du lot** (toutes en `ng`) ;
/// - `messages` : lignes humaines (canal 2 si side-band, sinon omises : le
///   motif `ng` reste visible) ;
/// - `None` si le client n'a pas négocié `report-status` (l'appelant répond
///   alors un `403` texte).
pub fn build_rejection_report(statuses: &[RefStatus], messages: &[String], caps: ClientCapabilities) -> Option<Vec<u8>> {
    if !caps.report_status {
        return None;
    }

    // Rapport report-status (identique en v1 et v2 pour unpack/ng).
    let mut report = pkt_line(b"unpack ok\n");
    for s in statuses {
        report.extend(pkt_line(format!("ng {} {}\n", one_line(&s.ref_name), one_line(&s.reason)).as_bytes()));
    }
    report.extend_from_slice(b"0000");

    if !(caps.side_band_64k || caps.side_band) {
        return Some(report);
    }

    // Side-band : tout est encapsulé, chaque paquet = pkt(band + données).
    let max_data = if caps.side_band_64k { MAX_PKT_LEN } else { MAX_SIDEBAND_SMALL } - 5;
    let mut out = Vec::new();
    for msg in messages {
        let mut line = one_line(msg);
        line.push('\n');
        for chunk in line.as_bytes().chunks(max_data) {
            let mut payload = vec![0x02];
            payload.extend_from_slice(chunk);
            out.extend(pkt_line(&payload));
        }
    }
    for chunk in report.chunks(max_data) {
        let mut payload = vec![0x01];
        payload.extend_from_slice(chunk);
        out.extend(pkt_line(&payload));
    }
    out.extend_from_slice(b"0000");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_line_with_caps(caps: &str) -> Vec<u8> {
        let line = format!(
            "{} {} refs/heads/main\0{caps}\n",
            "1".repeat(40),
            "2".repeat(40)
        );
        let mut buf = pkt_line(line.as_bytes());
        buf.extend_from_slice(b"0000");
        buf
    }

    /// Décode un flux pkt-line ; vérifie que chaque longueur est exacte.
    fn decode(mut buf: &[u8]) -> Vec<Option<Vec<u8>>> {
        let mut out = Vec::new();
        while !buf.is_empty() {
            let len = usize::from_str_radix(std::str::from_utf8(&buf[..4]).unwrap(), 16).unwrap();
            if len == 0 {
                out.push(None);
                buf = &buf[4..];
                continue;
            }
            assert!(len >= 4 && len <= buf.len(), "longueur pkt-line invalide : {len}");
            out.push(Some(buf[4..len].to_vec()));
            buf = &buf[len..];
        }
        out
    }

    fn statuses() -> Vec<RefStatus> {
        vec![
            RefStatus { ref_name: "refs/heads/main".into(), reason: "🛡️ branche protégée".into() },
            RefStatus { ref_name: "refs/heads/feat/x".into(), reason: "annulé : lot avec une branche protégée".into() },
        ]
    }

    #[test]
    fn parses_report_status_v1_v2_and_sideband() {
        let c = parse_capabilities(&first_line_with_caps(" report-status side-band-64k agent=git/2.47"));
        assert!(c.report_status && c.side_band_64k && !c.side_band);
        let c = parse_capabilities(&first_line_with_caps("report-status-v2 side-band quiet"));
        assert!(c.report_status && c.side_band && !c.side_band_64k);
        assert_eq!(parse_capabilities(&first_line_with_caps("ofs-delta")), ClientCapabilities::default());
        assert_eq!(parse_capabilities(b"00"), ClientCapabilities::default());
    }

    #[test]
    fn pkt_line_counts_utf8_bytes() {
        let p = pkt_line("🛡️\n".as_bytes());
        let expected = 4 + "🛡️\n".len();
        assert_eq!(&p[..4], format!("{expected:04x}").as_bytes());
        assert!(expected > 4 + 3, "l'emoji compte plusieurs octets");
    }

    #[test]
    fn no_report_status_means_no_report() {
        assert!(build_rejection_report(&statuses(), &[], ClientCapabilities::default()).is_none());
    }

    #[test]
    fn plain_report_has_one_ng_per_ref_and_flush() {
        let caps = ClientCapabilities { report_status: true, ..Default::default() };
        let out = build_rejection_report(&statuses(), &["ignored".into()], caps).unwrap();
        let pkts = decode(&out);
        assert_eq!(pkts[0].as_deref(), Some(&b"unpack ok\n"[..]));
        assert_eq!(pkts[1].as_deref(), Some("ng refs/heads/main 🛡️ branche protégée\n".as_bytes()));
        assert!(String::from_utf8(pkts[2].clone().unwrap()).unwrap().starts_with("ng refs/heads/feat/x "));
        assert_eq!(pkts[3], None, "flush final");
        assert_eq!(pkts.len(), 4);
    }

    #[test]
    fn sideband_wraps_messages_on_2_and_report_on_1_then_final_flush() {
        let caps = ClientCapabilities { report_status: true, side_band_64k: true, side_band: false };
        let msgs = vec!["🛡️ SHINOBI — `main` est protégée".to_string()];
        let out = build_rejection_report(&statuses(), &msgs, caps).unwrap();
        let pkts = decode(&out);

        // Canal 2 : message humain (terminé par \n).
        let m = pkts[0].clone().unwrap();
        assert_eq!(m[0], 0x02);
        assert_eq!(&m[1..], "🛡️ SHINOBI — `main` est protégée\n".as_bytes());

        // Canal 1 : rapport complet, lui-même un flux pkt-line valide terminé par 0000.
        let r = pkts[1].clone().unwrap();
        assert_eq!(r[0], 0x01);
        let inner = decode(&r[1..]);
        assert_eq!(inner[0].as_deref(), Some(&b"unpack ok\n"[..]));
        assert_eq!(inner.iter().filter(|p| p.as_deref().is_some_and(|l| l.starts_with(b"ng "))).count(), 2);
        assert_eq!(inner.last().unwrap(), &None);

        // Flush final hors bande.
        assert_eq!(pkts.last().unwrap(), &None);
        assert_eq!(pkts.len(), 3);
    }

    #[test]
    fn small_sideband_chunks_long_reports() {
        let caps = ClientCapabilities { report_status: true, side_band_64k: false, side_band: true };
        let many: Vec<RefStatus> = (0..40)
            .map(|i| RefStatus { ref_name: format!("refs/heads/branche-{i:03}"), reason: "annulé : lot avec une branche protégée".into() })
            .collect();
        let out = build_rejection_report(&many, &[], caps).unwrap();
        let pkts = decode(&out);
        assert!(pkts.iter().flatten().all(|p| p.len() + 4 <= MAX_SIDEBAND_SMALL));
        // Le rapport réassemblé (canal 1) reste un flux pkt-line valide.
        let report: Vec<u8> = pkts.iter().flatten().filter(|p| p[0] == 0x01).flat_map(|p| p[1..].to_vec()).collect();
        assert_eq!(decode(&report).iter().filter(|p| p.is_some()).count(), 41); // unpack + 40 ng
    }

    #[test]
    fn reasons_are_single_line() {
        let caps = ClientCapabilities { report_status: true, ..Default::default() };
        let s = [RefStatus { ref_name: "refs/heads/main".into(), reason: "a\nb".into() }];
        let out = build_rejection_report(&s, &[], caps).unwrap();
        assert!(decode(&out)[1].as_deref() == Some(&b"ng refs/heads/main a b\n"[..]));
    }
}

