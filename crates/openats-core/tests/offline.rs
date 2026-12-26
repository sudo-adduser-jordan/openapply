use openats_core::database::Database;
use openats_core::discovery::parse_jazzhr_feed;
use openats_core::models::{AtsType, Job};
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
    normalize_job(&mut job);
    db.insert_jobs(&[job.clone()]).unwrap();
    assert_eq!(db.read_jobs().unwrap().len(), 1);
    assert_eq!(db.read_recent_jobs().unwrap().len(), 1);

    let parquet_dir = dir.path().join("parquet");
    let rows = db.dump_jobs_recent(&parquet_dir).unwrap();
    assert_eq!(rows, 1);
    assert!(parquet_dir.join("jobs_recent.parquet").exists());
    let bytes = std::fs::read(parquet_dir.join("jobs_recent.parquet")).unwrap();
    let parsed = openats_core::parquet_io::jobs_from_parquet(&bytes).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].global_id, job.global_id);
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
