// Auto-ported discovery source survey from _sources.py
use crate::models::AtsType;

pub const SURVEY_DATE: &str = "2026-10-25";
pub const SURVEY_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceStatus {
    Live,
    AuthRequired,
    Dead,
    Blocked,
    Unverified,
}
impl SourceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::AuthRequired => "auth",
            Self::Dead => "dead",
            Self::Blocked => "blocked",
            Self::Unverified => "unverified",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Feed,
    Aggregator,
    Search,
    Directory,
    Enumeration,
}
impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Feed => "feed",
            Self::Aggregator => "aggregator",
            Self::Search => "search",
            Self::Directory => "directory",
            Self::Enumeration => "enumeration",
        }
    }
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DiscoverySource {
    pub label: String,
    pub url: String,
    pub kind: SourceKind,
    pub status: SourceStatus,
    pub notes: String,
    pub ats: Option<AtsType>,
}
impl DiscoverySource {
    pub fn new(
        label: &str,
        url: &str,
        kind: SourceKind,
        status: SourceStatus,
        notes: &str,
        ats: Option<AtsType>,
    ) -> Self {
        Self {
            label: label.into(),
            url: url.into(),
            kind,
            status,
            notes: notes.into(),
            ats,
        }
    }
}

pub fn sources() -> Vec<DiscoverySource> {
    vec![
    DiscoverySource::new("JazzHR XML feed", "https://app.jazz.co/feeds/google/xml/0", SourceKind::Feed, SourceStatus::Live, "5 shards; the only unauthenticated tenant directory found. Backs JazzHRSitemapDiscovery.", Some(AtsType::Jazzhr)),
    DiscoverySource::new("TheirStack API (real endpoint)", "https://api.theirstack.com/openapi.json", SourceKind::Aggregator, SourceStatus::AuthRequired, "POST /v1/jobs/search accepts url_domain_or (['jobs.lever.co','boards.greenhouse.io',...]) and returns job URLs the existing URL_PATTERN machinery can parse — one free key would feed ~13 ATS types. Unauthenticated calls return 401. Spec is public; the deleted aggregator.py pointed at the wrong host.", None),
    DiscoverySource::new("TheirStack website search (as coded)", "https://www.theirstack.com/api/v1/jobs/search", SourceKind::Aggregator, SourceStatus::Dead, "307 redirect to the Next.js app shell, then HTML, not JSON. This was the URL TheirStackDiscovery posted to.", None),
    DiscoverySource::new("JobsPipe boards API", "https://jobspipe.com/api/v1/boards", SourceKind::Aggregator, SourceStatus::Dead, "404. This was the URL JobsPipeDiscovery got from.", None),
    DiscoverySource::new("crt.sh certificate transparency", "https://crt.sh/?q=%25.jobs.lever.co&output=json", SourceKind::Enumeration, SourceStatus::Dead, "Tenant domains use wildcard certs, so the log yields one base name rather than thousands; the endpoint also 502s/timeouts.", None),
    DiscoverySource::new("HackerTarget passive DNS", "https://api.hackertarget.com/hostsearch/?q=jobs.lever.co", SourceKind::Enumeration, SourceStatus::Dead, "Returns the apex host only — tenants sit behind wildcard DNS.", None),
    DiscoverySource::new("Lever case studies", "https://www.lever.co/case-studies/", SourceKind::Directory, SourceStatus::Dead, "Representative of every vendor customer page probed (Ashby, Greenhouse, SmartRecruiters, Breezy, Pinpoint, BambooHR): vendor-owned subdomains only, no tenant URLs.", None),
    DiscoverySource::new("Ashby customers", "https://ashbyhq.com/customers", SourceKind::Directory, SourceStatus::Dead, "2.9MB page; a single incidental jobs.ashbyhq.com link, not a directory.", None),
    DiscoverySource::new("iCIMS customer stories", "https://www.icims.com/customers/", SourceKind::Directory, SourceStatus::Dead, "Representative of the careers.* host probe (Phenom, Avature, Teamtailor too): example/test hostnames and CDN assets only.", None),
    DiscoverySource::new("Teamtailor sitemap index", "https://www.teamtailor.com/sitemap.xml", SourceKind::Directory, SourceStatus::Dead, "sitemapindex -> sitemap-0.xml holds 9,655 URLs, all www.teamtailor.com marketing pages. Same shape for Breezy, Pinpoint, Lever, SmartRecruiters, Recruitee, Personio.", None),
    DiscoverySource::new("Workday customer stories", "https://www.workday.com/en-us/products/talent-management/customer-stories.html", SourceKind::Directory, SourceStatus::Dead, "No myworkdayjobs.com tenant URLs on the page.", None),
    DiscoverySource::new("Remotive jobs API", "https://remotive.com/api/remote-jobs", SourceKind::Aggregator, SourceStatus::Dead, "Free and keyless, but zero URLs on supported ATS job domains. Same for RemoteOK, Arbeitnow and Jobicy.", None),
    DiscoverySource::new("Google web search", "https://www.google.com/search?q=site%3Ajobs.lever.co&num=100", SourceKind::Search, SourceStatus::Blocked, "200 with 0 organic result hrefs (consent/JS wall). This is what the deleted services.discover.search module called.", None),
    DiscoverySource::new("DuckDuckGo HTML endpoint", "https://html.duckduckgo.com/html/?q=site%3Ajobs.lever.co", SourceKind::Search, SourceStatus::Blocked, "202 anomaly-detection page.", None),
    DiscoverySource::new("Bing web search", "https://www.bing.com/search?q=site%3Ajobs.lever.co&count=50", SourceKind::Search, SourceStatus::Blocked, "200 but only links back to Bing's own verticals — no organic results for a site: query.", None),
    DiscoverySource::new("Personio job board", "https://www.personio.com/job-board/", SourceKind::Directory, SourceStatus::Blocked, "429 rate-limited from this network; jobs.personio.com refused the connection outright. Unresolved rather than disproven.", None),
]
}
