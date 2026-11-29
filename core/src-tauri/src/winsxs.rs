//! DISM's `/AnalyzeComponentStore` report as numbers the WinSxS view can
//! draw. DISM writes it in the system's language, so values are read by
//! their place in the report, not by the words in front of them.

use serde::Serialize;

#[derive(Serialize, Debug, PartialEq)]
pub struct StoreReport {
    /// What Explorer counts: hard links shared with Windows counted twice.
    explorer_bytes: Option<u64>,
    actual_bytes: Option<u64>,
    shared_bytes: Option<u64>,
    backups_bytes: Option<u64>,
    cache_bytes: Option<u64>,
    /// As DISM wrote them: a date in the system's format, "Yes" or "Tak".
    last_cleanup: String,
    reclaimable_packages: u64,
    recommended: String,
}

/// "7.41 GB", "7,41 GB", "259.23 MB", "512 bytes", "1,2 Go". A unit this
/// does not know (another script's letters) leaves the size unread.
fn size(text: &str) -> Option<u64> {
    let (number, unit) = text.trim().split_once(' ').unwrap_or((text.trim(), "B"));
    let number: f64 = number.replace(',', ".").parse().ok()?;
    let scale = match unit.trim().chars().next()? {
        'T' | 't' => 1u64 << 40,
        'G' | 'g' => 1 << 30,
        'M' | 'm' => 1 << 20,
        'K' | 'k' => 1 << 10,
        'B' | 'b' | 'o' => 1,
        _ => return None,
    };
    Some((number * scale as f64).round() as u64)
}

/// The report's eight "label : value" lines, the last eight in the output:
/// a language that spaces its colons (French) gives the version lines above
/// them the same shape. `None` when the output is not such a report — or
/// when the count is not a number, which is how a missing or extra line
/// shows: every value after it would sit one place off.
pub fn parse(output: &str) -> Option<StoreReport> {
    let values: Vec<&str> = output.lines().filter_map(|l| l.split_once(" : ").map(|(_, v)| v.trim())).collect();
    let [explorer, actual, shared, backups, cache, last_cleanup, packages, recommended] = values.get(values.len().checked_sub(8)?..)? else {
        return None;
    };
    Some(StoreReport {
        explorer_bytes: size(explorer),
        actual_bytes: size(actual),
        shared_bytes: size(shared),
        backups_bytes: size(backups),
        cache_bytes: size(cache),
        last_cleanup: last_cleanup.to_string(),
        reclaimable_packages: packages.parse().ok()?,
        recommended: recommended.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;

    /// DISM's report as Windows 11 prints it in English.
    #[test]
    fn an_english_report_reads_as_numbers() {
        let output = "Deployment Image Servicing and Management tool\r\nVersion: 10.0.22621.1\r\n\r\nImage Version: 10.0.22631.2715\r\n\r\n\
[==========================100.0%==========================]\r\n\r\nComponent Store (WinSxS) information:\r\n\r\n\
Windows Explorer Reported Size of Component Store : 8.12 GB\r\n\r\nActual Size of Component Store : 7.89 GB\r\n\r\n\
    Shared with Windows : 5.61 GB\r\n    Backups and Disabled Features : 2.03 GB\r\n    Cache and Temporary Data :  250.12 MB\r\n\r\n\
Date of Last Cleanup : 2023-11-14 10:22:41\r\n\r\nNumber of Reclaimable Packages : 3\r\nComponent Store Cleanup Recommended : Yes\r\n\r\n\
The operation completed successfully.\r\n";
        let report = parse(output).expect("a report");
        assert_eq!(report.actual_bytes, Some((7.89 * GB as f64).round() as u64));
        assert_eq!(report.cache_bytes, Some((250.12 * MB as f64).round() as u64));
        assert_eq!((report.last_cleanup.as_str(), report.reclaimable_packages, report.recommended.as_str()), ("2023-11-14 10:22:41", 3, "Yes"));
    }

    /// French spaces its colons, so the version lines look like values too;
    /// its decimal comma and "Go" read the same as the English.
    #[test]
    fn a_french_report_takes_its_last_eight_values() {
        let output = "Version : 10.0.19041.3636\nVersion de l'image : 10.0.19045.3693\n\
Taille du magasin des composants signalée par l'Explorateur Windows : 6,95 Go\nTaille réelle du magasin des composants : 6,71 Go\n\
Partagé avec Windows : 4,92 Go\nSauvegardes et fonctionnalités désactivées : 1,52 Go\nCache et données temporaires : 0 octets\n\
Date du dernier nettoyage : 2023-10-02 18:31:07\nNombre de packages récupérables : 0\nNettoyage du magasin des composants recommandé : Non\n";
        let report = parse(output).expect("a report");
        assert_eq!(report.explorer_bytes, Some((6.95 * GB as f64).round() as u64));
        assert_eq!((report.cache_bytes, report.reclaimable_packages, report.recommended.as_str()), (Some(0), 0, "Non"));
    }

    #[test]
    fn anything_else_is_not_a_report() {
        assert_eq!(parse("Error: 87\n\nThe parameter is incorrect.\n"), None);
        // One line short: the recommendation lands where the count belongs.
        let shifted = "A : 8 GB\nB : 7 GB\nC : 5 GB\nD : 2 GB\nE : 1 GB\nF : 2023-11-14\nG : 3\nH : Yes\nI : No\n";
        assert_eq!(parse(shifted), None);
        assert_eq!(size("7,41 ГБ"), None);
    }
}
