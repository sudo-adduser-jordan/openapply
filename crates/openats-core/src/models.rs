use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtsType {
    Ashby,
    Avature,
    Cornerstone,
    Eightfold,
    Gem,
    Greenhouse,
    Icims,
    JoinCom,
    Lever,
    Mercor,
    Oracle,
    Personio,
    Phenom,
    Pinpoint,
    Recruiterbox,
    Rippling,
    Smartrecruiters,
    Successfactors,
    Workable,
    Workday,
    Amazon,
    Apple,
    Google,
    Meta,
    Tesla,
    Tiktok,
    Uber,
    Usajobs,
    Bundesagentur,
    Arbetsformedlingen,
    Eures,
    Welcometothejungle,
    Getonbrd,
    Wanted,
    Remoteok,
    Weworkremotely,
    Programathor,
    Builtin,
    Jobsch,
    JobsCz,
    Manfred,
    Thehub,
    Ycombinator,
    Wellfound,
    InfojobsEs,
    Bamboohr,
    Breezy,
    Jazzhr,
    Recruitee,
    Taleo,
    Teamtailor,
    Jobscore,
    Comeet,
    Recruiterflow,
    Homerun,
    Hiringthing,
    Paylocity,
    Custom,
}

impl AtsType {
    pub const ALL: &'static [AtsType] = &[
        AtsType::Ashby,
        AtsType::Avature,
        AtsType::Cornerstone,
        AtsType::Eightfold,
        AtsType::Gem,
        AtsType::Greenhouse,
        AtsType::Icims,
        AtsType::JoinCom,
        AtsType::Lever,
        AtsType::Mercor,
        AtsType::Oracle,
        AtsType::Personio,
        AtsType::Phenom,
        AtsType::Pinpoint,
        AtsType::Recruiterbox,
        AtsType::Rippling,
        AtsType::Smartrecruiters,
        AtsType::Successfactors,
        AtsType::Workable,
        AtsType::Workday,
        AtsType::Amazon,
        AtsType::Apple,
        AtsType::Google,
        AtsType::Meta,
        AtsType::Tesla,
        AtsType::Tiktok,
        AtsType::Uber,
        AtsType::Usajobs,
        AtsType::Bundesagentur,
        AtsType::Arbetsformedlingen,
        AtsType::Eures,
        AtsType::Welcometothejungle,
        AtsType::Getonbrd,
        AtsType::Wanted,
        AtsType::Remoteok,
        AtsType::Weworkremotely,
        AtsType::Programathor,
        AtsType::Builtin,
        AtsType::Jobsch,
        AtsType::JobsCz,
        AtsType::Manfred,
        AtsType::Thehub,
        AtsType::Ycombinator,
        AtsType::Wellfound,
        AtsType::InfojobsEs,
        AtsType::Bamboohr,
        AtsType::Breezy,
        AtsType::Jazzhr,
        AtsType::Recruitee,
        AtsType::Taleo,
        AtsType::Teamtailor,
        AtsType::Jobscore,
        AtsType::Comeet,
        AtsType::Recruiterflow,
        AtsType::Homerun,
        AtsType::Hiringthing,
        AtsType::Paylocity,
        AtsType::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AtsType::Ashby => "ashby",
            AtsType::Avature => "avature",
            AtsType::Cornerstone => "cornerstone",
            AtsType::Eightfold => "eightfold",
            AtsType::Gem => "gem",
            AtsType::Greenhouse => "greenhouse",
            AtsType::Icims => "icims",
            AtsType::JoinCom => "join_com",
            AtsType::Lever => "lever",
            AtsType::Mercor => "mercor",
            AtsType::Oracle => "oracle",
            AtsType::Personio => "personio",
            AtsType::Phenom => "phenom",
            AtsType::Pinpoint => "pinpoint",
            AtsType::Recruiterbox => "recruiterbox",
            AtsType::Rippling => "rippling",
            AtsType::Smartrecruiters => "smartrecruiters",
            AtsType::Successfactors => "successfactors",
            AtsType::Workable => "workable",
            AtsType::Workday => "workday",
            AtsType::Amazon => "amazon",
            AtsType::Apple => "apple",
            AtsType::Google => "google",
            AtsType::Meta => "meta",
            AtsType::Tesla => "tesla",
            AtsType::Tiktok => "tiktok",
            AtsType::Uber => "uber",
            AtsType::Usajobs => "usajobs",
            AtsType::Bundesagentur => "bundesagentur",
            AtsType::Arbetsformedlingen => "arbetsformedlingen",
            AtsType::Eures => "eures",
            AtsType::Welcometothejungle => "welcometothejungle",
            AtsType::Getonbrd => "getonbrd",
            AtsType::Wanted => "wanted",
            AtsType::Remoteok => "remoteok",
            AtsType::Weworkremotely => "weworkremotely",
            AtsType::Programathor => "programathor",
            AtsType::Builtin => "builtin",
            AtsType::Jobsch => "jobsch",
            AtsType::JobsCz => "jobs_cz",
            AtsType::Manfred => "manfred",
            AtsType::Thehub => "thehub",
            AtsType::Ycombinator => "ycombinator",
            AtsType::Wellfound => "wellfound",
            AtsType::InfojobsEs => "infojobs_es",
            AtsType::Bamboohr => "bamboohr",
            AtsType::Breezy => "breezy",
            AtsType::Jazzhr => "jazzhr",
            AtsType::Recruitee => "recruitee",
            AtsType::Taleo => "taleo",
            AtsType::Teamtailor => "teamtailor",
            AtsType::Jobscore => "jobscore",
            AtsType::Comeet => "comeet",
            AtsType::Recruiterflow => "recruiterflow",
            AtsType::Homerun => "homerun",
            AtsType::Hiringthing => "hiringthing",
            AtsType::Paylocity => "paylocity",
            AtsType::Custom => "custom",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|ats| ats.as_str() == value)
    }

    pub fn is_disabled(self) -> bool {
        let _ = self;
        false
    }
}

impl fmt::Display for AtsType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for AtsType {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s).ok_or_else(|| format!("unknown ATS type: {s}"))
    }
}

pub fn disabled_ats() -> Vec<AtsType> {
    AtsType::ALL
        .iter()
        .copied()
        .filter(|ats| ats.is_disabled())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum SalaryPeriod {
    Hour,
    Day,
    Week,
    Month,
    Year,
}

impl SalaryPeriod {
    pub fn as_str(self) -> &'static str {
        match self {
            SalaryPeriod::Hour => "HOUR",
            SalaryPeriod::Day => "DAY",
            SalaryPeriod::Week => "WEEK",
            SalaryPeriod::Month => "MONTH",
            SalaryPeriod::Year => "YEAR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EmploymentType {
    FullTime,
    PartTime,
    Contract,
    Intern,
    Temporary,
}

impl EmploymentType {
    pub fn as_str(self) -> &'static str {
        match self {
            EmploymentType::FullTime => "FULL_TIME",
            EmploymentType::PartTime => "PART_TIME",
            EmploymentType::Contract => "CONTRACT",
            EmploymentType::Intern => "INTERN",
            EmploymentType::Temporary => "TEMPORARY",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Salary {
    pub currency: String,
    pub period: SalaryPeriod,
    pub min_amount: Option<f64>,
    pub max_amount: Option<f64>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Company {
    pub slug: String,
    pub name: String,
    pub ats: AtsType,
    pub careers_url: Option<String>,
    pub website: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchListEntry {
    pub ats: String,
    pub company_name: String,
    pub company_slug: String,
    pub notes: String,
    pub created_at: Option<String>,
}

fn valid_ats_id(value: &Option<String>) -> Option<String> {
    let stripped = value.as_deref()?.trim();
    if stripped.is_empty()
        || stripped
            .chars()
            .any(|c| matches!(c, '\0' | '\t' | '\r' | '\n'))
    {
        None
    } else {
        Some(stripped.to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub global_id: String,
    pub url: String,
    pub title: String,
    pub company: String,
    pub ats_type: AtsType,
    pub ats_id: Option<String>,
    pub location: Option<String>,
    pub country_iso: Option<String>,
    pub region: Option<String>,
    pub is_remote: Option<bool>,
    pub salary_currency: Option<String>,
    pub salary_period: Option<String>,
    pub salary_summary: Option<String>,
    pub salary_min: Option<f64>,
    pub salary_max: Option<f64>,
    pub employment_type: Option<String>,
    pub department: Option<String>,
    pub requisition_id: Option<String>,
    pub description: Option<String>,
    pub posted_at: Option<String>,
    pub fetched_at: Option<String>,
    pub language: Option<String>,
    pub raw: Option<serde_json::Value>,
    pub team: Option<String>,
    pub apply_url: Option<String>,
    pub commitment: Option<String>,
    pub workplace_type: Option<String>,
    pub locations: Option<Vec<String>>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub experience: Option<String>,
    pub application_deadline: Option<String>,
    pub source_created_at: Option<String>,
    pub source_updated_at: Option<String>,
    pub company_website: Option<String>,
}

impl Job {
    pub fn new(
        url: impl Into<String>,
        title: impl Into<String>,
        company: impl Into<String>,
        ats_type: AtsType,
        ats_id: Option<String>,
    ) -> Self {
        let mut job = Self {
            global_id: String::new(),
            url: url.into(),
            title: title.into(),
            company: company.into(),
            ats_type,
            ats_id,
            location: None,
            country_iso: None,
            region: None,
            is_remote: None,
            salary_currency: None,
            salary_period: None,
            salary_summary: None,
            salary_min: None,
            salary_max: None,
            employment_type: None,
            department: None,
            requisition_id: None,
            description: None,
            posted_at: None,
            fetched_at: Some(now_iso()),
            language: None,
            raw: None,
            team: None,
            apply_url: None,
            commitment: None,
            workplace_type: None,
            locations: None,
            lat: None,
            lon: None,
            experience: None,
            application_deadline: None,
            source_created_at: None,
            source_updated_at: None,
            company_website: None,
        };
        job.finalize();
        job
    }

    pub fn finalize(&mut self) {
        match valid_ats_id(&self.ats_id) {
            Some(id) => {
                self.ats_id = Some(id.clone());
                let tenant = posting_tenant(self.ats_type, &self.url);
                self.global_id = match tenant {
                    Some(tenant) => format!("{}:{}:{}", self.ats_type.as_str(), tenant, id),
                    None => format!("{}:{}", self.ats_type.as_str(), id),
                };
            }
            None => {
                self.global_id = Uuid::new_v4().to_string();
            }
        }
    }

    pub fn salary(&self) -> Option<Salary> {
        let currency = self.salary_currency.clone()?;
        let period = match self.salary_period.as_deref() {
            Some("HOUR") => SalaryPeriod::Hour,
            Some("DAY") => SalaryPeriod::Day,
            Some("WEEK") => SalaryPeriod::Week,
            Some("MONTH") => SalaryPeriod::Month,
            _ => SalaryPeriod::Year,
        };
        Some(Salary {
            currency,
            period,
            min_amount: self.salary_min,
            max_amount: self.salary_max,
            summary: self.salary_summary.clone(),
        })
    }

    pub fn truncate_description(&mut self) {
        if let Some(description) = &self.description {
            if description.chars().count() > 25_000 {
                self.description = Some(description.chars().take(25_000).collect());
            }
        }
    }

    pub fn compact_raw(&mut self) {
        if let Some(raw) = &self.raw {
            let text = raw.to_string();
            if text.len() > 25_000 {
                self.raw = None;
            }
        }
    }
}

fn posting_tenant(ats_type: AtsType, url: &str) -> Option<String> {
    if !matches!(
        ats_type,
        AtsType::Avature
            | AtsType::Bamboohr
            | AtsType::Cornerstone
            | AtsType::Eightfold
            | AtsType::Icims
            | AtsType::Personio
            | AtsType::Phenom
            | AtsType::Successfactors
            | AtsType::Taleo
            | AtsType::Recruiterflow
    ) {
        return None;
    }
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.trim_start_matches("www.").to_lowercase();
    if host.is_empty() {
        return None;
    }
    if matches!(ats_type, AtsType::Taleo) {
        let org = parsed
            .query_pairs()
            .find(|(key, _)| key == "org")
            .map(|(_, value)| value.trim().to_uppercase())
            .filter(|value| !value.is_empty());
        if let Some(org) = org {
            return Some(format!("{host}/{org}"));
        }
    }
    if matches!(ats_type, AtsType::Recruiterflow) {
        if let Some(segment) = parsed.path().split('/').find(|segment| !segment.is_empty()) {
            return Some(format!("{host}/{segment}"));
        }
    }
    Some(host)
}

pub fn now_iso() -> String {
    let now: DateTime<Utc> = Utc::now();
    now.to_rfc3339_opts(chrono::SecondsFormat::Micros, false)
}
