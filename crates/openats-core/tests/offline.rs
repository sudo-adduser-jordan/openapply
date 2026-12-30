use std::collections::HashMap;

use openats_core::database::Database;
use openats_core::discovery::parse_jazzhr_feed;
use openats_core::models::{AtsType, Job};
use openats_core::parquet_io::write_string_table_parquet;
use openats_core::utils::{infer_is_remote, normalize_job, parse_salary_range};

#[test]
fn job_global_id_and_fallback() {
    let job = Job::new(
        "https://example.test/job",
        "Engineer",
        "Acme",
        AtsType::Greenhouse,
        Some(" 42 ".to_string()),
    );
    assert_eq!(job.ats_id.as_deref(), Some("42"));
    assert_eq!(job.global_id, "greenhouse:42");

    let fallback = Job::new(
        "https://example.test/job",
        "Engineer",
        "Acme",
        AtsType::Lever,
        Some("bad\nid".to_string()),
    );
    assert!(fallback.global_id.len() >= 32);
}

#[test]
fn salary_and_remote_inference() {
    let (min, max) = parse_salary_range(Some("$120K - $160K"));
    assert_eq!(min, Some(120_000.0));
    assert_eq!(max, Some(160_000.0));
    assert_eq!(infer_is_remote(Some("Remote Engineer")), Some(true));
    assert_eq!(infer_is_remote(Some("Distributed Systems Engineer")), None);
}

#[test]
fn tenant_scoped_global_ids_do_not_collide_across_boards() {
    let first = Job::new(
        "https://acme.jobs.personio.com/job/42",
        "Engineer",
        "Acme",
        AtsType::Personio,
        Some("42".to_string()),
    );
    let second = Job::new(
        "https://globex.jobs.personio.com/job/42",
        "Engineer",
        "Globex",
        AtsType::Personio,
        Some("42".to_string()),
    );
    assert_eq!(first.global_id, "personio:acme.jobs.personio.com:42");
    assert_eq!(second.global_id, "personio:globex.jobs.personio.com:42");
    assert_ne!(first.global_id, second.global_id);

    let taleo = Job::new(
        "https://phf.tbe.taleo.net/phf1/ats/careers/v2/viewRequisition?org=ACME&cws=1&rid=7",
        "Engineer",
        "Acme",
        AtsType::Taleo,
        Some("7".to_string()),
    );
    assert_eq!(taleo.global_id, "taleo:phf.tbe.taleo.net/ACME:7");

    let recruiterflow = Job::new(
        "https://recruiterflow.com/acme/jobs/123",
        "Engineer",
        "Acme",
        AtsType::Recruiterflow,
        Some("123".to_string()),
    );
    assert_eq!(
        recruiterflow.global_id,
        "recruiterflow:recruiterflow.com/acme:123"
    );
}

#[test]
fn normalize_job_derives_remote_and_salary_from_summary() {
    let mut job = Job::new(
        "https://example.test/job",
        "Remote Data Engineer",
        "Acme",
        AtsType::Greenhouse,
        Some("99".to_string()),
    );
    job.salary_summary = Some("$120K - $160K".to_string());
    normalize_job(&mut job);
    assert_eq!(job.is_remote, Some(true));
    assert_eq!(job.salary_min, Some(120_000.0));
    assert_eq!(job.salary_max, Some(160_000.0));
}

#[test]
fn normalizes_location_and_language() {
    let mut job = Job::new(
        "https://example.test/job",
        "Software Engineer",
        "Acme",
        AtsType::Ashby,
        Some("abc".to_string()),
    );
    job.location = Some("Berlin, Germany".to_string());
    normalize_job(&mut job);
    assert_eq!(job.country_iso.as_deref(), Some("DE"));
    assert_eq!(job.region.as_deref(), Some("Europe"));
    assert_eq!(job.language.as_deref(), Some("de"));
}

#[test]
fn database_roundtrip_and_parquet_export() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    let mut job = Job::new(
        "https://example.test/job",
        "Engineer",
        "Acme",
        AtsType::Greenhouse,
        Some("42".to_string()),
    );
    job.posted_at = Some(openats_core::models::now_iso());
    job.description = Some("Long description".to_string());
    job.raw = Some(serde_json::json!({"source": "test"}));
    job.team = Some("Platform".to_string());
    job.apply_url = Some("https://example.test/apply".to_string());
    job.commitment = Some("Full-time".to_string());
    job.workplace_type = Some("remote".to_string());
    job.locations = Some(vec![
        "Berlin, Germany".to_string(),
        "Paris, France".to_string(),
    ]);
    job.lat = Some(52.52);
    job.lon = Some(13.405);
    job.experience = Some("3".to_string());
    job.application_deadline = Some("2027-01-01T00:00:00Z".to_string());
    job.source_created_at = Some("2026-12-01T00:00:00Z".to_string());
    job.source_updated_at = Some("2026-12-02T00:00:00Z".to_string());
    job.company_website = Some("https://acme.test".to_string());
    normalize_job(&mut job);
    db.insert_jobs(&[job.clone()]).unwrap();
    assert_eq!(db.read_jobs().unwrap().len(), 1);
    assert_eq!(db.read_recent_jobs().unwrap().len(), 1);
    let summaries = db.read_job_summaries().unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].global_id, job.global_id);
    assert_eq!(summaries[0].description, None);
    assert_eq!(summaries[0].raw, None);
    assert_eq!(summaries[0].fetched_at, job.fetched_at);
    assert_eq!(summaries[0].team.as_deref(), Some("Platform"));
    assert_eq!(
        summaries[0].locations,
        Some(vec![
            "Berlin, Germany".to_string(),
            "Paris, France".to_string()
        ])
    );
    assert_eq!(summaries[0].lat, Some(52.52));
    assert_eq!(
        summaries[0].company_website.as_deref(),
        Some("https://acme.test")
    );

    let read_back = db.read_jobs().unwrap();
    assert_eq!(
        read_back[0].apply_url.as_deref(),
        Some("https://example.test/apply")
    );
    assert_eq!(read_back[0].workplace_type.as_deref(), Some("remote"));
    assert_eq!(
        read_back[0].application_deadline.as_deref(),
        Some("2027-01-01T00:00:00Z")
    );

    let parquet_dir = dir.path().join("parquet");
    let rows = db.dump_jobs_recent(&parquet_dir).unwrap();
    assert_eq!(rows, 1);
    assert!(parquet_dir.join("jobs_recent.parquet").exists());
    let bytes = std::fs::read(parquet_dir.join("jobs_recent.parquet")).unwrap();
    let parsed = openats_core::parquet_io::jobs_from_parquet(&bytes).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].global_id, job.global_id);
    assert_eq!(parsed[0].team.as_deref(), Some("Platform"));
    assert_eq!(parsed[0].lon, Some(13.405));
    assert_eq!(parsed[0].experience.as_deref(), Some("3"));
    assert_eq!(parsed[0].fetched_at, job.fetched_at);
    assert_eq!(
        parsed[0].source_updated_at.as_deref(),
        Some("2026-12-02T00:00:00Z")
    );
}

#[test]
fn clear_jobs_removes_all_jobs_and_recent_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    let mut first = Job::new(
        "https://example.test/jobs/1",
        "Engineer",
        "Acme",
        AtsType::Greenhouse,
        Some("1".to_string()),
    );
    first.posted_at = Some(openats_core::models::now_iso());
    let mut second = Job::new(
        "https://example.test/jobs/2",
        "Developer",
        "Acme",
        AtsType::Greenhouse,
        Some("2".to_string()),
    );
    second.posted_at = Some(openats_core::models::now_iso());
    db.insert_jobs(&[first, second]).unwrap();
    assert_eq!(db.read_jobs().unwrap().len(), 2);
    assert_eq!(db.read_recent_jobs().unwrap().len(), 2);

    assert_eq!(db.clear_jobs().unwrap(), 2);
    assert!(db.read_jobs().unwrap().is_empty());
    assert!(db.read_recent_jobs().unwrap().is_empty());
    assert_eq!(db.clear_jobs().unwrap(), 0);
}

#[test]
fn seeds_companies_watchlists_and_ats_without_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();

    let companies_path = dir.path().join("companies.parquet");
    let companies_columns = vec!["ats", "name", "slug", "url"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let company_rows = vec![HashMap::from([
        ("ats".to_string(), Some("greenhouse".to_string())),
        ("name".to_string(), Some("Acme".to_string())),
        ("slug".to_string(), Some("acme".to_string())),
        ("url".to_string(), Some("https://acme.test".to_string())),
    ])];
    write_string_table_parquet(&companies_path, &companies_columns, &company_rows).unwrap();
    db.load_companies_from_parquet(&companies_path).unwrap();
    assert_eq!(db.company_count().unwrap(), 1);

    let ats_path = dir.path().join("ats.parquet");
    let ats_columns = vec!["ats", "name", "slug", "url", "raw"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let ats_rows = vec![HashMap::from([
        ("ats".to_string(), Some("greenhouse".to_string())),
        ("name".to_string(), Some("Greenhouse".to_string())),
        ("slug".to_string(), Some("greenhouse".to_string())),
        (
            "url".to_string(),
            Some("https://greenhouse.test".to_string()),
        ),
        ("raw".to_string(), Some("{}".to_string())),
    ])];
    write_string_table_parquet(&ats_path, &ats_columns, &ats_rows).unwrap();
    let ats_bytes = std::fs::read(&ats_path).unwrap();
    assert_eq!(db.load_ats_bytes(&ats_bytes).unwrap(), 1);
    assert_eq!(db.ats_count().unwrap(), 1);
    assert_eq!(db.read_tables("ats").unwrap().len(), 1);

    let watchlists_dir = dir.path().join("watchlists");
    std::fs::create_dir_all(&watchlists_dir).unwrap();
    let watchlist_path = watchlists_dir.join("500.parquet");
    let watchlist_columns = vec!["name", "company_slug", "ats_id", "ats_type", "ats"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let watchlist_rows = vec![HashMap::from([
        ("name".to_string(), Some("Acme".to_string())),
        ("company_slug".to_string(), Some("acme".to_string())),
        ("ats_id".to_string(), Some("greenhouse".to_string())),
        ("ats_type".to_string(), Some("greenhouse".to_string())),
        ("ats".to_string(), Some("greenhouse".to_string())),
    ])];
    write_string_table_parquet(&watchlist_path, &watchlist_columns, &watchlist_rows).unwrap();
    assert_eq!(db.load_watchlists_dir(&watchlists_dir).unwrap(), 1);
    assert_eq!(db.watchlist_count().unwrap(), 1);

    assert_eq!(db.read_jobs().unwrap().len(), 0);
    assert_eq!(db.read_recent_jobs().unwrap().len(), 0);
    assert_eq!(db.get_meta("seed_version").unwrap(), None);
    db.set_meta("seed_version", "1").unwrap();
    assert_eq!(db.get_meta("seed_version").unwrap().as_deref(), Some("1"));
}

#[test]
fn keeps_unmatched_watchlist_rows_and_same_company_in_multiple_watchlists() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    db.insert_company("greenhouse", "Acme", "acme", "https://acme.test")
        .unwrap();

    let write_names = |name: &str, names: &[&str]| {
        let path = dir.path().join(format!("{name}.parquet"));
        let columns = vec!["name".to_string()];
        let rows = names
            .iter()
            .map(|value| HashMap::from([("name".to_string(), Some((*value).to_string()))]))
            .collect::<Vec<_>>();
        write_string_table_parquet(&path, &columns, &rows).unwrap();
        std::fs::read(&path).unwrap()
    };
    let sources = vec![
        (
            "500".to_string(),
            write_names("500", &["Acme", "Unknown Co", "Unknown Co"]),
        ),
        ("1000".to_string(), write_names("1000", &["Acme"])),
    ];
    assert_eq!(db.load_watchlists_bytes(&sources).unwrap(), 3);
    assert_eq!(db.watchlist_count().unwrap(), 3);
    assert_eq!(db.read_watchlists(Some("500")).unwrap().len(), 2);
    assert_eq!(db.read_watchlists(Some("1000")).unwrap().len(), 1);
}

#[test]
fn collect_all_includes_previously_disabled_ats_and_same_slug_companies() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    db.insert_company(
        "join_com",
        "Join One",
        "joinone",
        "https://join.com/companies/joinone",
    )
    .unwrap();
    db.insert_company("successfactors", "Acme", "jobs", "https://jobs.acme.test")
        .unwrap();
    db.insert_company(
        "successfactors",
        "Globex",
        "jobs",
        "https://jobs.globex.test",
    )
    .unwrap();

    let items = openats_core::operations::all_company_items(&db, &[]).unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().any(|item| item.ats == AtsType::JoinCom));
    assert_eq!(
        items
            .iter()
            .filter(|item| item.ats == AtsType::Successfactors)
            .count(),
        2
    );
}

#[test]
fn derives_ats_rows_from_initialized_companies() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    let companies_path = dir.path().join("companies.parquet");
    let columns = vec!["ats", "name", "slug", "url"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    let rows = vec![
        HashMap::from([
            ("ats".to_string(), Some("greenhouse".to_string())),
            ("name".to_string(), Some("Acme".to_string())),
            ("slug".to_string(), Some("acme".to_string())),
            ("url".to_string(), Some("https://acme.test".to_string())),
        ]),
        HashMap::from([
            ("ats".to_string(), Some("lever".to_string())),
            ("name".to_string(), Some("Globex".to_string())),
            ("slug".to_string(), Some("globex".to_string())),
            ("url".to_string(), Some("https://globex.test".to_string())),
        ]),
        HashMap::from([
            ("ats".to_string(), Some("greenhouse".to_string())),
            ("name".to_string(), Some("Initech".to_string())),
            ("slug".to_string(), Some("initech".to_string())),
            ("url".to_string(), Some("https://initech.test".to_string())),
        ]),
    ];
    write_string_table_parquet(&companies_path, &columns, &rows).unwrap();
    db.load_companies_from_parquet(&companies_path).unwrap();
    assert_eq!(db.load_ats_from_companies().unwrap(), 2);
    assert_eq!(db.ats_count().unwrap(), 2);
    assert_eq!(db.read_jobs().unwrap().len(), 0);
}

#[test]
fn rejects_empty_ats_seed_parquet() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::new(dir.path().join("openats.db"));
    db.initialize().unwrap();
    let ats_path = dir.path().join("ats.parquet");
    let columns = vec!["ats", "name", "slug", "url", "raw"]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    write_string_table_parquet(&ats_path, &columns, &[]).unwrap();
    let bytes = std::fs::read(&ats_path).unwrap();
    assert!(db.load_ats_bytes(&bytes).is_err());
}

#[test]
fn parses_jazzhr_feed_offline() {
    let xml = r#"<urlset>
        <url><loc>https://acme.applytojob.com/apply/abc/Engineer</loc></url>
        <url><loc>https://acme.applytojob.com/apply/def/Designer</loc></url>
        <url><loc>https://globex.applytojob.com/apply/ghi/Manager</loc></url>
        <url><loc>https://example.test/other</loc></url>
    </urlset>"#;
    let companies = parse_jazzhr_feed(xml);
    let slugs: Vec<&str> = companies
        .iter()
        .map(|company| company.slug.as_str())
        .collect();
    assert_eq!(slugs, vec!["acme", "globex"]);
}
