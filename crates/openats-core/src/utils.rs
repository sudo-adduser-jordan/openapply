use regex::Regex;
use std::sync::OnceLock;

use crate::countries::{country_to_region, infer_country_iso, infer_language};
use crate::models::Job;

pub fn slugify(text: &str) -> String {
    let mut cleaned = String::new();
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == ' ' || ch == '-' {
            cleaned.push(ch);
        }
    }
    let hyphenated = cleaned.replace(' ', "-");
    let collapsed = Regex::new(r"-+").unwrap().replace_all(&hyphenated, "-");
    collapsed.trim_matches('-').to_string()
}

pub fn infer_is_remote(title: Option<&str>) -> Option<bool> {
    let title = title?.trim();
    if title.is_empty() {
        return None;
    }
    const KEYWORDS: &[&str] = &["remote", "anywhere", "work from home", "wfh", "telework"];
    let lower = title.to_lowercase();
    if KEYWORDS.iter().any(|keyword| lower.contains(keyword)) {
        Some(true)
    } else {
        None
    }
}

fn parse_salary_token(num: &str, unit: Option<&str>) -> Option<f64> {
    let mut cleaned = num.replace(',', "").replace(' ', "");
    cleaned = cleaned.trim_end_matches('.').to_string();
    let dots = cleaned.matches('.').count();
    if dots > 1 {
        let mut seen = 0;
        let target = dots - 1;
        let mut out = String::new();
        for ch in cleaned.chars() {
            if ch == '.' && seen < target {
                seen += 1;
                continue;
            }
            out.push(ch);
        }
        cleaned = out;
    }
    let value = cleaned.parse::<f64>().ok()?;
    let multiplier = match unit.map(|u| u.to_lowercase()) {
        Some(u) if u.starts_with('k') || u == "thousand" => 1_000.0,
        Some(u) if u.starts_with('m') || u == "million" => 1_000_000.0,
        _ => 1.0,
    };
    Some(value * multiplier)
}

pub fn parse_salary_range(text: Option<&str>) -> (Option<f64>, Option<f64>) {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return (None, None);
    };
    static RANGE_RE: OnceLock<Regex> = OnceLock::new();
    static SINGLE_RE: OnceLock<Regex> = OnceLock::new();
    let range_re = RANGE_RE.get_or_init(|| Regex::new(
        r"(?x)(?:[$£€¥]|CA\$|US\$|A\$|NZ\$|HK\$|S\$|R\$)?\s*(\d[\d,. ]*)\s*([KMkm]|thousand|million)?\s*(?:[-–—~]|to)\s*(?:[$£€¥]|CA\$|US\$|A\$|NZ\$|HK\$|S\$|R\$)?\s*(\d[\d,. ]*)\s*([KMkm]|thousand|million)?"
    ).unwrap());
    let single_re = SINGLE_RE.get_or_init(|| {
        Regex::new(r"(?x)(?:[$£€¥]|CA\$|US\$|A\$)?\s*(\d[\d,. ]{2,})\s*([KMkm]|thousand|million)?")
            .unwrap()
    });
    if let Some(caps) = range_re.captures(text) {
        let lo = parse_salary_token(&caps[1], caps.get(2).map(|m| m.as_str()));
        let hi = parse_salary_token(&caps[3], caps.get(4).map(|m| m.as_str()));
        if let (Some(mut lo), Some(mut hi)) = (lo, hi) {
            if lo > hi {
                std::mem::swap(&mut lo, &mut hi);
            }
            return (Some(lo), Some(hi));
        }
    }
    if let Some(caps) = single_re.captures(text) {
        let value = parse_salary_token(&caps[1], caps.get(2).map(|m| m.as_str()));
        return (value, value);
    }
    (None, None)
}

pub fn normalize_job(job: &mut Job) {
    if job.country_iso.is_none() {
        job.country_iso = infer_country_iso(job.location.as_deref());
    }
    if job.region.is_none() {
        job.region = country_to_region(job.country_iso.as_deref());
    }
    if job.language.is_none() {
        job.language = infer_language(job.country_iso.as_deref());
    }
    if job.is_remote.is_none() {
        job.is_remote = infer_is_remote(Some(&job.title));
    }
    if job.salary_min.is_none() && job.salary_max.is_none() {
        let (min, max) = parse_salary_range(job.salary_summary.as_deref());
        job.salary_min = min;
        job.salary_max = max;
    }
    job.truncate_description();
}
