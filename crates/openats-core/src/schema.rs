// Auto-ported SQL constants from openats database.py
pub const CLEAR_WATCHLISTS: &str = r####"DELETE FROM watchlists"####;
pub const CREATE_APP_META_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS app_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
)
"####;
pub const CREATE_ATS_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS ats (
    ats TEXT,
    name TEXT,
    slug TEXT,
    url TEXT,
    raw TEXT
)
"####;
pub const CREATE_INDEX_ATS_ATS: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_ats_ats ON ats(ats)"####;
pub const CREATE_COMPANIES_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS companies (
    ats TEXT,
    name TEXT,
    slug TEXT,
    url TEXT,
    active INTEGER DEFAULT 1,
    last_collected_at TEXT,
    last_jobs_count TEXT,
    last_url_check TEXT
)
"####;
pub const CREATE_INDEX_COMPANIES_ATS: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_companies_ats ON companies(ats)"####;
pub const CREATE_INDEX_COMPANIES_NAME: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_companies_name ON companies(name)"####;
pub const CREATE_INDEX_COMPANIES_SLUG: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_companies_slug ON companies(slug)"####;
pub const CREATE_INDEX_COMPANIES_URL: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_companies_url ON companies(url)"####;
pub const CREATE_INDEX_JOBS_ATS_TYPE: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_ats_type ON "jobs"(ats_type)"####;
pub const CREATE_INDEX_JOBS_ATS_TYPE_POSTED_AT: &str = r####"CREATE INDEX IF NOT EXISTS idx_jobs_ats_type_posted_at ON "jobs"(ats_type, posted_at)"####;
pub const CREATE_INDEX_JOBS_COMPANY: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_company ON "jobs"(company)"####;
pub const CREATE_INDEX_JOBS_COMPANY_POSTED_AT: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_company_posted_at ON "jobs"(company, posted_at)"####;
pub const CREATE_INDEX_JOBS_COUNTRY_ISO: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_country_iso ON "jobs"(country_iso)"####;
pub const CREATE_INDEX_JOBS_LANGUAGE: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_language ON "jobs"(language)"####;
pub const CREATE_INDEX_JOBS_POSTED_AT: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_posted_at ON "jobs"(posted_at)"####;
pub const CREATE_INDEX_JOBS_RECENT_POSTED_AT: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_recent_posted_at ON "jobs_recent"(posted_at)"####;
pub const CREATE_INDEX_JOBS_REGION: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_jobs_region ON "jobs"(region)"####;
pub const CREATE_INDEX_WATCHLISTS_WATCHLIST: &str =
    r####"CREATE INDEX IF NOT EXISTS idx_watchlists_watchlist ON watchlists(watchlist)"####;
pub const CREATE_JOBS_RECENT_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS jobs_recent (
    global_id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    company TEXT NOT NULL,
    ats_type TEXT NOT NULL,
    ats_id TEXT,
    location TEXT,
    country_iso TEXT,
    region TEXT,
    is_remote INTEGER,
    salary_currency TEXT,
    salary_period TEXT,
    salary_summary TEXT,
    salary_min REAL,
    salary_max REAL,
    employment_type TEXT,
    department TEXT,
    requisition_id TEXT,
    description TEXT,
    posted_at TEXT,
    fetched_at TEXT,
    language TEXT,
    raw TEXT,
    team TEXT,
    apply_url TEXT,
    commitment TEXT,
    workplace_type TEXT,
    locations TEXT,
    lat REAL,
    lon REAL,
    experience TEXT,
    application_deadline TEXT,
    source_created_at TEXT,
    source_updated_at TEXT,
    company_website TEXT
)
"####;
pub const CREATE_JOBS_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS jobs (
    global_id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    company TEXT NOT NULL,
    ats_type TEXT NOT NULL,
    ats_id TEXT,
    location TEXT,
    country_iso TEXT,
    region TEXT,
    is_remote INTEGER,
    salary_currency TEXT,
    salary_period TEXT,
    salary_summary TEXT,
    salary_min REAL,
    salary_max REAL,
    employment_type TEXT,
    department TEXT,
    requisition_id TEXT,
    description TEXT,
    posted_at TEXT,
    fetched_at TEXT,
    language TEXT,
    raw TEXT,
    team TEXT,
    apply_url TEXT,
    commitment TEXT,
    workplace_type TEXT,
    locations TEXT,
    lat REAL,
    lon REAL,
    experience TEXT,
    application_deadline TEXT,
    source_created_at TEXT,
    source_updated_at TEXT,
    company_website TEXT
)
"####;
pub const CREATE_TABLE_TEMPLATE: &str =
    r####"CREATE TABLE IF NOT EXISTS "{table_name}" ({column_defs})"####;
pub const CREATE_TRIGGER_JOBS_DELETE_RECENT: &str = r####"
CREATE TRIGGER IF NOT EXISTS trg_jobs_after_delete
AFTER DELETE ON jobs
BEGIN
    DELETE FROM jobs_recent WHERE global_id = OLD.global_id;
END;
"####;
pub const CREATE_TRIGGER_JOBS_INSERT_RECENT: &str = r####"
CREATE TRIGGER IF NOT EXISTS trg_jobs_after_insert
AFTER INSERT ON jobs
WHEN NEW.posted_at IS NOT NULL AND NEW.posted_at >= replace(datetime('now', '-24 hours'), ' ', 'T')
BEGIN
    INSERT OR IGNORE INTO jobs_recent VALUES (
        NEW.global_id, NEW.url, NEW.title, NEW.company, NEW.ats_type,
        NEW.ats_id, NEW.location, NEW.country_iso, NEW.region,
        NEW.is_remote, NEW.salary_currency, NEW.salary_period,
        NEW.salary_summary, NEW.salary_min, NEW.salary_max,
        NEW.employment_type, NEW.department, NEW.requisition_id,
        NEW.description, NEW.posted_at,
        NEW.fetched_at, NEW.language, NEW.raw,
        NEW.team, NEW.apply_url, NEW.commitment, NEW.workplace_type,
        NEW.locations, NEW.lat, NEW.lon, NEW.experience,
        NEW.application_deadline, NEW.source_created_at,
        NEW.source_updated_at, NEW.company_website
    );
END;
"####;
pub const CREATE_TRIGGER_JOBS_UPDATE_RECENT: &str = r####"
CREATE TRIGGER IF NOT EXISTS trg_jobs_after_update
AFTER UPDATE ON jobs
BEGIN
    DELETE FROM jobs_recent
    WHERE global_id = NEW.global_id
      AND (NEW.posted_at IS NULL OR NEW.posted_at < replace(datetime('now', '-24 hours'), ' ', 'T'));

    INSERT OR REPLACE INTO jobs_recent
    SELECT NEW.global_id, NEW.url, NEW.title, NEW.company, NEW.ats_type,
           NEW.ats_id, NEW.location, NEW.country_iso, NEW.region,
           NEW.is_remote, NEW.salary_currency, NEW.salary_period,
           NEW.salary_summary, NEW.salary_min, NEW.salary_max,
           NEW.employment_type, NEW.department, NEW.requisition_id,
           NEW.description, NEW.posted_at,
           NEW.fetched_at, NEW.language, NEW.raw,
           NEW.team, NEW.apply_url, NEW.commitment, NEW.workplace_type,
           NEW.locations, NEW.lat, NEW.lon, NEW.experience,
           NEW.application_deadline, NEW.source_created_at,
           NEW.source_updated_at, NEW.company_website
    WHERE NEW.posted_at IS NOT NULL AND NEW.posted_at >= replace(datetime('now', '-24 hours'), ' ', 'T');
END;
"####;
pub const CREATE_UNIQUE_INDEX_COMPANIES: &str =
    r####"CREATE UNIQUE INDEX IF NOT EXISTS idx_companies_unique ON companies(ats, name, slug)"####;
pub const CREATE_VIEW_JUNIOR_US_DEVELOPER: &str = r####"
CREATE VIEW IF NOT EXISTS view_junior_us_developer AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%developer%'
AND "title" LIKE '%junior%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_JUNIOR_US_DEVELOPER_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_junior_us_developer_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%developer%'
AND "title" LIKE '%junior%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_JUNIOR_US_SOFTWARE: &str = r####"
CREATE VIEW IF NOT EXISTS view_junior_us_software AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%software%'
AND "title" LIKE '%junior%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_JUNIOR_US_SOFTWARE_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_junior_us_software_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%software%'
AND "title" LIKE '%junior%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_BACKEND: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_backend AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%backend%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_BACKEND_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_backend_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%backend%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DATABASE: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_database AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%database%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DATABASE_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_database_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%database%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DEVELOPER: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_developer AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%developer%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DEVELOPER_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_developer_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%developer%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DEVOPS: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_devops AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%devops%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_DEVOPS_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_devops_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%devops%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_ENTRY_LEVEL: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_entry_level AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE 1=1

    AND (
        "title" LIKE '%junior%'
        OR "title" LIKE '% jr%'
        OR "title" LIKE '%jr %'
        OR "title" LIKE '%entry level%'
        OR "title" LIKE '%entry-level%'
        OR "title" LIKE '%new grad%'
        OR "title" LIKE '%new graduate%'
        OR "title" LIKE '%recent grad%'
        OR "title" LIKE '%graduate%'
        OR "title" LIKE '%associate%'
        OR "title" LIKE '%early career%'
        OR "title" LIKE '%early-career%'
        OR "title" LIKE '%apprentice%'
        OR "title" LIKE '%trainee%'
        OR "title" LIKE '%foundation%'
        OR "title" LIKE '%rotational%'
        OR "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
        OR "title" LIKE '%co-op%'
        OR "title" LIKE '%coop%'
        OR "title" LIKE '%engineer i%'
        OR "title" LIKE '%developer i%'
        OR "title" LIKE '%level 1%'
        OR "title" LIKE '% l1%'
        OR "title" LIKE '%l1 %'
    )


    AND (
        "title" LIKE '%software%'
        OR "title" LIKE '%engineer%'
        OR "title" LIKE '%developer%'
        OR "title" LIKE '% sde%'
        OR "title" LIKE '%sde %'
        OR "title" LIKE '%programmer%'
        OR "title" LIKE '%frontend%'
        OR "title" LIKE '%backend%'
        OR "title" LIKE '%fullstack%'
        OR "title" LIKE '%full stack%'
        OR "title" LIKE '% web%'
        OR "title" LIKE '%mobile%'
        OR "title" LIKE '%ios%'
        OR "title" LIKE '%android%'
        OR "title" LIKE '%qa%'
        OR "title" LIKE '%devops%'
        OR "title" LIKE '%data%'
        OR "title" LIKE '%security%'
        OR "title" LIKE '% ai%'
        OR "title" LIKE '%ai %'
        OR "title" LIKE '% ml%'
        OR "title" LIKE '%ml %'
    )


    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_ENTRY_LEVEL_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_entry_level_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE 1=1

    AND (
        "title" LIKE '%junior%'
        OR "title" LIKE '% jr%'
        OR "title" LIKE '%jr %'
        OR "title" LIKE '%entry level%'
        OR "title" LIKE '%entry-level%'
        OR "title" LIKE '%new grad%'
        OR "title" LIKE '%new graduate%'
        OR "title" LIKE '%recent grad%'
        OR "title" LIKE '%graduate%'
        OR "title" LIKE '%associate%'
        OR "title" LIKE '%early career%'
        OR "title" LIKE '%early-career%'
        OR "title" LIKE '%apprentice%'
        OR "title" LIKE '%trainee%'
        OR "title" LIKE '%foundation%'
        OR "title" LIKE '%rotational%'
        OR "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
        OR "title" LIKE '%co-op%'
        OR "title" LIKE '%coop%'
        OR "title" LIKE '%engineer i%'
        OR "title" LIKE '%developer i%'
        OR "title" LIKE '%level 1%'
        OR "title" LIKE '% l1%'
        OR "title" LIKE '%l1 %'
    )


    AND (
        "title" LIKE '%software%'
        OR "title" LIKE '%engineer%'
        OR "title" LIKE '%developer%'
        OR "title" LIKE '% sde%'
        OR "title" LIKE '%sde %'
        OR "title" LIKE '%programmer%'
        OR "title" LIKE '%frontend%'
        OR "title" LIKE '%backend%'
        OR "title" LIKE '%fullstack%'
        OR "title" LIKE '%full stack%'
        OR "title" LIKE '% web%'
        OR "title" LIKE '%mobile%'
        OR "title" LIKE '%ios%'
        OR "title" LIKE '%android%'
        OR "title" LIKE '%qa%'
        OR "title" LIKE '%devops%'
        OR "title" LIKE '%data%'
        OR "title" LIKE '%security%'
        OR "title" LIKE '% ai%'
        OR "title" LIKE '%ai %'
        OR "title" LIKE '% ml%'
        OR "title" LIKE '%ml %'
    )


    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_FRONTEND: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_frontend AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%frontend%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_FRONTEND_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_frontend_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%frontend%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_FULLSTACK: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_fullstack AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE ("title" LIKE '%full stack%' OR "title" LIKE '%fullstack%')

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_FULLSTACK_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_fullstack_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE ("title" LIKE '%full stack%' OR "title" LIKE '%fullstack%')

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_INTERN: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_intern AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE 1=1

    AND (
        "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
    )


    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_INTERN_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_intern_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE 1=1

    AND (
        "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
    )


    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_NEW_GRAD: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_new_grad AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%new grad%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_NEW_GRAD_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_new_grad_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%new grad%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_NURSING: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_nursing AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE 1=1

    AND (
        "title" LIKE '%nursing%'
        OR "title" LIKE '%nurse%'
        OR "title" LIKE '% rn%'
        OR "title" LIKE '%rn -%'
        OR "title" LIKE '%rn,%'
        OR "title" LIKE '%rn.%'
        OR "title" LIKE '%rn/%'
        OR "title" LIKE '%rn-%'
        OR "title" LIKE '%nurse practitioner%'
        OR "title" LIKE '% np%'
        OR "title" LIKE '%np -%'
        OR "title" LIKE '%np,%'
        OR "title" LIKE '%np/%'
        OR "title" LIKE '%lpn%'
        OR "title" LIKE '%lvn%'
        OR "title" LIKE '%cna%'
        OR "title" LIKE '%crna%'
        OR "title" LIKE '% bsn%'
        OR "title" LIKE '%bsn %'
        OR "title" LIKE '%travel nurse%'
        OR "title" LIKE '%charge nurse%'
    )

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_NURSING_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_nursing_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE 1=1

    AND (
        "title" LIKE '%nursing%'
        OR "title" LIKE '%nurse%'
        OR "title" LIKE '% rn%'
        OR "title" LIKE '%rn -%'
        OR "title" LIKE '%rn,%'
        OR "title" LIKE '%rn.%'
        OR "title" LIKE '%rn/%'
        OR "title" LIKE '%rn-%'
        OR "title" LIKE '%nurse practitioner%'
        OR "title" LIKE '% np%'
        OR "title" LIKE '%np -%'
        OR "title" LIKE '%np,%'
        OR "title" LIKE '%np/%'
        OR "title" LIKE '%lpn%'
        OR "title" LIKE '%lvn%'
        OR "title" LIKE '%cna%'
        OR "title" LIKE '%crna%'
        OR "title" LIKE '% bsn%'
        OR "title" LIKE '%bsn %'
        OR "title" LIKE '%travel nurse%'
        OR "title" LIKE '%charge nurse%'
    )

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_SOFTWARE: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_software AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs"
WHERE "title" LIKE '%software%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "title" NOT LIKE '%vp,%'
AND "title" NOT LIKE '%vice%'
AND "title" NOT LIKE '%president%'
AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_VIEW_US_SOFTWARE_24H: &str = r####"
CREATE VIEW IF NOT EXISTS view_us_software_24h AS
SELECT "url", "title", "is_remote", "company", "ats_type", "location", "country_iso" FROM "jobs_recent"
WHERE "title" LIKE '%software%'

    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'

AND "country_iso" LIKE '%US%'
ORDER BY "is_remote" DESC, "posted_at" DESC
"####;
pub const CREATE_WATCHLISTS_TABLE: &str = r####"
CREATE TABLE IF NOT EXISTS watchlists (
    ats TEXT NOT NULL,
    company_name TEXT NOT NULL,
    company_slug TEXT NOT NULL,
    watchlist TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(watchlist, ats, company_slug, company_name)
)
"####;
pub const DATABASE_PATH: &str = r####"data/database.db"####;
pub const DELETE_ATS: &str = r####"DELETE FROM ats"####;
pub const DELETE_COMPANIES: &str = r####"DELETE FROM companies"####;
pub const DELETE_JOBS: &str = r####"DELETE FROM jobs"####;
pub const DELETE_JOBS_BATCH_TEMPLATE: &str = r####"DELETE FROM jobs WHERE global_id IN ({})"####;
pub const DELETE_JOBS_RECENT: &str = r####"DELETE FROM jobs_recent"####;
pub const DELETE_JOBS_RECENT_STALE: &str = r####"DELETE FROM jobs_recent WHERE posted_at < replace(datetime('now', '-24 hours'), ' ', 'T')"####;
pub const DELETE_UNWATCHED_COMPANIES: &str = r####"DELETE FROM companies WHERE (ats, slug) NOT IN (SELECT ats, company_slug FROM watchlists)"####;
pub const DELETE_WATCHLIST: &str =
    r####"DELETE FROM watchlists WHERE ats = ? AND company_slug = ?"####;
pub const DROP_TRIGGER_JOBS_DELETE_RECENT: &str =
    r####"DROP TRIGGER IF EXISTS trg_jobs_after_delete"####;
pub const DROP_TRIGGER_JOBS_INSERT_RECENT: &str =
    r####"DROP TRIGGER IF EXISTS trg_jobs_after_insert"####;
pub const DROP_TRIGGER_JOBS_UPDATE_RECENT: &str =
    r####"DROP TRIGGER IF EXISTS trg_jobs_after_update"####;
pub const DROP_JOBS_RECENT_TABLE: &str = r####"DROP TABLE IF EXISTS jobs_recent"####;
pub const DROP_JOBS_TABLE: &str = r####"DROP TABLE IF EXISTS jobs"####;
pub const ENTRY_LEVEL_MATCH: &str = r####"
    AND (
        "title" LIKE '%junior%'
        OR "title" LIKE '% jr%'
        OR "title" LIKE '%jr %'
        OR "title" LIKE '%entry level%'
        OR "title" LIKE '%entry-level%'
        OR "title" LIKE '%new grad%'
        OR "title" LIKE '%new graduate%'
        OR "title" LIKE '%recent grad%'
        OR "title" LIKE '%graduate%'
        OR "title" LIKE '%associate%'
        OR "title" LIKE '%early career%'
        OR "title" LIKE '%early-career%'
        OR "title" LIKE '%apprentice%'
        OR "title" LIKE '%trainee%'
        OR "title" LIKE '%foundation%'
        OR "title" LIKE '%rotational%'
        OR "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
        OR "title" LIKE '%co-op%'
        OR "title" LIKE '%coop%'
        OR "title" LIKE '%engineer i%'
        OR "title" LIKE '%developer i%'
        OR "title" LIKE '%level 1%'
        OR "title" LIKE '% l1%'
        OR "title" LIKE '%l1 %'
    )
"####;
pub const INSERT_ATS_FROM_COMPANIES: &str = r####"
INSERT OR IGNORE INTO ats (ats, name, slug, url, raw)
SELECT DISTINCT ats, ats, ats, '', NULL
FROM companies
WHERE ats IS NOT NULL AND trim(ats) != ''
ORDER BY ats
"####;
pub const INSERT_COMPANIES_BATCH_TEMPLATE: &str =
    r####"INSERT OR IGNORE INTO companies ({columns}) VALUES {placeholders}"####;
pub const INSERT_COMPANY: &str =
    r####"INSERT OR IGNORE INTO companies (ats, name, slug, url) VALUES (?, ?, ?, ?)"####;
pub const INSERT_INTO_TABLE_TEMPLATE: &str =
    r####"INSERT OR IGNORE INTO "{table_name}" ({columns}) VALUES {placeholders}"####;
pub const INSERT_JOBS_TEMPLATE: &str =
    r####"INSERT OR IGNORE INTO "{table}" ({columns}) VALUES {placeholders}"####;
pub const INSERT_WATCHLIST: &str = r####"INSERT OR IGNORE INTO watchlists (ats, company_name, company_slug, watchlist) VALUES (?, ?, ?, ?)"####;
pub const INTERN_TITLE_MATCH: &str = r####"
    AND (
        "title" LIKE 'intern %'
        OR "title" LIKE '% intern %'
        OR "title" LIKE '% intern'
        OR "title" LIKE 'intern'
        OR "title" LIKE '%internship%'
    )
"####;
pub const JOBS_RECENT_TABLE: &str = r####"jobs_recent"####;
pub const JOBS_TABLE: &str = r####"jobs"####;
pub const NOT_SENIOR_MANAGER: &str = r####"
    AND "title" NOT LIKE '%senior%'
    AND "title" NOT LIKE '%director%'
    AND "title" NOT LIKE '%sr.%'
    AND "title" NOT LIKE '%sr %'
    AND "title" NOT LIKE '%manager%'
    AND "title" NOT LIKE '%principal%'
    AND "title" NOT LIKE '%lead%'
    AND "title" NOT LIKE '%vp of%'
"####;
pub const NURSING_TITLE_MATCH: &str = r####"
    AND (
        "title" LIKE '%nursing%'
        OR "title" LIKE '%nurse%'
        OR "title" LIKE '% rn%'
        OR "title" LIKE '%rn -%'
        OR "title" LIKE '%rn,%'
        OR "title" LIKE '%rn.%'
        OR "title" LIKE '%rn/%'
        OR "title" LIKE '%rn-%'
        OR "title" LIKE '%nurse practitioner%'
        OR "title" LIKE '% np%'
        OR "title" LIKE '%np -%'
        OR "title" LIKE '%np,%'
        OR "title" LIKE '%np/%'
        OR "title" LIKE '%lpn%'
        OR "title" LIKE '%lvn%'
        OR "title" LIKE '%cna%'
        OR "title" LIKE '%crna%'
        OR "title" LIKE '% bsn%'
        OR "title" LIKE '%bsn %'
        OR "title" LIKE '%travel nurse%'
        OR "title" LIKE '%charge nurse%'
    )
"####;
pub const PRAGMA_BUSY_TIMEOUT: &str = r####"PRAGMA busy_timeout = 5000"####;
pub const PRAGMA_CACHE_SIZE: &str = r####"PRAGMA cache_size = -64000"####;
pub const PRAGMA_JOURNAL_WAL: &str = r####"PRAGMA journal_mode=WAL"####;
pub const PRAGMA_MMAP_SIZE: &str = r####"PRAGMA mmap_size = 268435456"####;
pub const PRAGMA_SYNCHRONOUS_NORMAL: &str = r####"PRAGMA synchronous=NORMAL"####;
pub const PRAGMA_TABLE_INFO_COMPANIES: &str = r####"PRAGMA table_info(companies)"####;
pub const PRAGMA_TABLE_INFO_JOBS: &str = r####"PRAGMA table_info(jobs)"####;
pub const PRAGMA_TABLE_INFO_JOBS_RECENT: &str = r####"PRAGMA table_info(jobs_recent)"####;
pub const PRAGMA_TABLE_INFO_TEMPLATE: &str = r####"PRAGMA table_info("{table_name}")"####;
pub const PRAGMA_TEMP_STORE: &str = r####"PRAGMA temp_store = MEMORY"####;
pub const SELECT_ALL_COMPANIES: &str = r####"SELECT * FROM companies"####;
pub const SELECT_APP_META: &str = r####"SELECT value FROM app_meta WHERE key = ?"####;
pub const SELECT_ATS: &str = r####"SELECT * FROM ats ORDER BY ats"####;
pub const SELECT_ATS_COUNT: &str = r####"SELECT COUNT(*) FROM ats"####;
pub const SELECT_JOBS_COUNT: &str = r####"SELECT COUNT(*) FROM jobs"####;
pub const SELECT_JOBS_RECENT_COUNT: &str = r####"SELECT COUNT(*) FROM jobs_recent"####;
pub const SELECT_ALL_FROM_TABLE_TEMPLATE: &str = r####"SELECT * FROM "{table_name}""####;
pub const SELECT_COMPANIES_ATS: &str = r####"SELECT ats, name, slug, url FROM companies"####;
pub const SELECT_COMPANIES_BY_NAME: &str =
    r####"SELECT ats, name, slug FROM companies WHERE name = ?"####;
pub const SELECT_COMPANIES_COUNT: &str = r####"SELECT COUNT(*) FROM companies"####;
pub const SELECT_COMPANIES_FOR_VALIDATION: &str = r####"SELECT rowid, name, slug, url FROM companies WHERE url IS NOT NULL AND url != '' ORDER BY RANDOM()"####;
pub const SELECT_COMPANIES_SLUG_URL: &str =
    r####"SELECT slug, url FROM companies WHERE url IS NOT NULL AND url != ''"####;
pub const SELECT_DISTINCT_ATS_TYPES: &str =
    r####"SELECT DISTINCT ats_type FROM "jobs" ORDER BY ats_type"####;
pub const SELECT_DISTINCT_COMPANIES: &str =
    r####"SELECT DISTINCT company FROM jobs ORDER BY company"####;
pub const SELECT_DISTINCT_SOURCES: &str =
    r####"SELECT DISTINCT watchlist FROM watchlists WHERE watchlist != '' ORDER BY watchlist"####;
pub const SELECT_JOBS_BY_ATS_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE ats_type = ?"####;
pub const SELECT_JOBS_BY_ATS_THIN_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE ats_type = ? ORDER BY posted_at DESC"####;
pub const SELECT_JOBS_BY_COMPANIES_TEMPLATE: &str =
    r####"SELECT * FROM jobs WHERE company IN ({placeholders}) ORDER BY company"####;
pub const SELECT_JOBS_BY_COMPANY_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE company = ? ORDER BY company"####;
pub const SELECT_JOBS_BY_COMPANY_THIN_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE company = ? ORDER BY posted_at DESC"####;
pub const SELECT_JOBS_COLUMNS_TEMPLATE: &str = r####"SELECT {columns} FROM "{table}""####;
pub const SELECT_JOBS_FOR_VALIDATION: &str = r####"SELECT global_id, url, title FROM jobs"####;
pub const SELECT_JOBS_SINCE_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE posted_at >= ?"####;
pub const SELECT_JOBS_SINCE_THIN_TEMPLATE: &str =
    r####"SELECT {columns} FROM "{table}" WHERE posted_at >= ? ORDER BY posted_at DESC"####;
pub const SELECT_NON_STANDARD_TABLES: &str = r####"SELECT name FROM sqlite_master WHERE type='table' AND name NOT IN ('companies', 'jobs', 'watchlists', 'jobs_recent', 'ats', 'app_meta', 'sqlite_sequence')"####;
pub const SELECT_UNWATCHED_COMPANIES_COUNT: &str = r####"SELECT COUNT(*) FROM companies c WHERE NOT EXISTS (SELECT 1 FROM watchlists w WHERE w.ats = c.ats AND w.company_slug = c.slug)"####;
pub const SELECT_WATCHLISTS: &str = r####"SELECT * FROM watchlists ORDER BY created_at DESC"####;
pub const SELECT_WATCHLISTS_BY_SOURCE: &str =
    r####"SELECT * FROM watchlists WHERE watchlist = ? ORDER BY company_name"####;
pub const SELECT_WATCHLISTS_COUNT: &str = r####"SELECT COUNT(*) FROM watchlists"####;
pub const SELECT_WATCHLIST_CHECK: &str =
    r####"SELECT COUNT(*) FROM watchlists WHERE ats = ? AND company_slug = ?"####;
pub const UPSERT_APP_META: &str = r####"INSERT INTO app_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value"####;
pub const SOFTWARE_LEANING_MATCH: &str = r####"
    AND (
        "title" LIKE '%software%'
        OR "title" LIKE '%engineer%'
        OR "title" LIKE '%developer%'
        OR "title" LIKE '% sde%'
        OR "title" LIKE '%sde %'
        OR "title" LIKE '%programmer%'
        OR "title" LIKE '%frontend%'
        OR "title" LIKE '%backend%'
        OR "title" LIKE '%fullstack%'
        OR "title" LIKE '%full stack%'
        OR "title" LIKE '% web%'
        OR "title" LIKE '%mobile%'
        OR "title" LIKE '%ios%'
        OR "title" LIKE '%android%'
        OR "title" LIKE '%qa%'
        OR "title" LIKE '%devops%'
        OR "title" LIKE '%data%'
        OR "title" LIKE '%security%'
        OR "title" LIKE '% ai%'
        OR "title" LIKE '%ai %'
        OR "title" LIKE '% ml%'
        OR "title" LIKE '%ml %'
    )
"####;

pub const ALL_VIEW_STATEMENTS: &[&str] = &[
    CREATE_VIEW_JUNIOR_US_DEVELOPER,
    CREATE_VIEW_JUNIOR_US_DEVELOPER_24H,
    CREATE_VIEW_JUNIOR_US_SOFTWARE,
    CREATE_VIEW_JUNIOR_US_SOFTWARE_24H,
    CREATE_VIEW_US_BACKEND,
    CREATE_VIEW_US_BACKEND_24H,
    CREATE_VIEW_US_DATABASE,
    CREATE_VIEW_US_DATABASE_24H,
    CREATE_VIEW_US_DEVELOPER,
    CREATE_VIEW_US_DEVELOPER_24H,
    CREATE_VIEW_US_DEVOPS,
    CREATE_VIEW_US_DEVOPS_24H,
    CREATE_VIEW_US_ENTRY_LEVEL,
    CREATE_VIEW_US_ENTRY_LEVEL_24H,
    CREATE_VIEW_US_FRONTEND,
    CREATE_VIEW_US_FRONTEND_24H,
    CREATE_VIEW_US_FULLSTACK,
    CREATE_VIEW_US_FULLSTACK_24H,
    CREATE_VIEW_US_INTERN,
    CREATE_VIEW_US_INTERN_24H,
    CREATE_VIEW_US_NEW_GRAD,
    CREATE_VIEW_US_NEW_GRAD_24H,
    CREATE_VIEW_US_NURSING,
    CREATE_VIEW_US_NURSING_24H,
    CREATE_VIEW_US_SOFTWARE,
    CREATE_VIEW_US_SOFTWARE_24H,
];
pub const ALL_INDEX_STATEMENTS: &[&str] = &[
    CREATE_INDEX_COMPANIES_ATS,
    CREATE_INDEX_COMPANIES_NAME,
    CREATE_INDEX_COMPANIES_SLUG,
    CREATE_INDEX_COMPANIES_URL,
    CREATE_INDEX_JOBS_ATS_TYPE,
    CREATE_INDEX_JOBS_ATS_TYPE_POSTED_AT,
    CREATE_INDEX_JOBS_COMPANY,
    CREATE_INDEX_JOBS_COMPANY_POSTED_AT,
    CREATE_INDEX_JOBS_COUNTRY_ISO,
    CREATE_INDEX_JOBS_LANGUAGE,
    CREATE_INDEX_JOBS_POSTED_AT,
    CREATE_INDEX_JOBS_RECENT_POSTED_AT,
    CREATE_INDEX_JOBS_REGION,
    CREATE_INDEX_WATCHLISTS_WATCHLIST,
];
pub const ALL_TRIGGER_STATEMENTS: &[&str] = &[
    CREATE_TRIGGER_JOBS_DELETE_RECENT,
    CREATE_TRIGGER_JOBS_INSERT_RECENT,
    CREATE_TRIGGER_JOBS_UPDATE_RECENT,
];
