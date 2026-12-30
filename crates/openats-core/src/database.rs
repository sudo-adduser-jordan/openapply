use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::models::{AtsType, Company, Job, WatchListEntry};
use crate::parquet_io::{
    job_column_value, read_parquet_rows, write_jobs_parquet, write_string_table_parquet,
    JOB_COLUMNS,
};
use crate::schema;

#[derive(Debug, Clone)]
pub struct Database {
    path: PathBuf,
}

impl Database {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn connect(&self) -> Result<Connection> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let connection = Connection::open(&self.path)?;
        connection.execute_batch(schema::PRAGMA_BUSY_TIMEOUT)?;
        Ok(connection)
    }

    pub fn initialize(&self) -> Result<()> {
        let connection = self.connect()?;
        self.initialize_connection(&connection)
    }

    pub fn initialize_connection(&self, connection: &Connection) -> Result<()> {
        for pragma in [
            schema::PRAGMA_JOURNAL_WAL,
            schema::PRAGMA_SYNCHRONOUS_NORMAL,
            schema::PRAGMA_CACHE_SIZE,
            schema::PRAGMA_BUSY_TIMEOUT,
            schema::PRAGMA_TEMP_STORE,
            schema::PRAGMA_MMAP_SIZE,
        ] {
            let _ = connection.execute_batch(pragma);
        }
        connection.execute_batch(schema::CREATE_APP_META_TABLE)?;
        connection.execute_batch(schema::CREATE_ATS_TABLE)?;
        connection.execute_batch(schema::CREATE_INDEX_ATS_ATS)?;
        connection.execute_batch(schema::CREATE_COMPANIES_TABLE)?;
        let existing: Vec<String> = connection
            .prepare(schema::PRAGMA_TABLE_INFO_COMPANIES)?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(std::result::Result::ok)
            .collect();
        for (name, definition) in [
            ("active", "INTEGER DEFAULT 1"),
            ("last_collected_at", "TEXT"),
            ("last_jobs_count", "TEXT"),
            ("last_url_check", "TEXT"),
        ] {
            if !existing.contains(&name.to_string()) {
                let _ = connection.execute(
                    &format!("ALTER TABLE companies ADD COLUMN {name} {definition}"),
                    [],
                );
            }
        }
        connection.execute_batch(schema::CREATE_JOBS_TABLE)?;
        let existing_job_columns: Vec<String> = connection
            .prepare(schema::PRAGMA_TABLE_INFO_JOBS)?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(std::result::Result::ok)
            .collect();
        for (name, definition) in [
            ("team", "TEXT"),
            ("apply_url", "TEXT"),
            ("commitment", "TEXT"),
            ("workplace_type", "TEXT"),
            ("locations", "TEXT"),
            ("lat", "REAL"),
            ("lon", "REAL"),
            ("experience", "TEXT"),
            ("application_deadline", "TEXT"),
            ("source_created_at", "TEXT"),
            ("source_updated_at", "TEXT"),
            ("company_website", "TEXT"),
        ] {
            if !existing_job_columns.contains(&name.to_string()) {
                let _ = connection.execute(
                    &format!("ALTER TABLE jobs ADD COLUMN {name} {definition}"),
                    [],
                );
            }
        }
        let _ = connection.execute_batch(schema::DROP_TRIGGER_JOBS_DELETE_RECENT);
        let _ = connection.execute_batch(schema::DROP_TRIGGER_JOBS_INSERT_RECENT);
        let _ = connection.execute_batch(schema::DROP_TRIGGER_JOBS_UPDATE_RECENT);
        let recent_stale = connection
            .prepare(schema::PRAGMA_TABLE_INFO_JOBS_RECENT)
            .ok()
            .and_then(|mut statement| {
                let columns: Vec<String> = statement
                    .query_map([], |row| row.get::<_, String>(1))
                    .ok()?
                    .filter_map(std::result::Result::ok)
                    .collect();
                Some(columns != JOB_COLUMNS)
            })
            .unwrap_or(false);
        if recent_stale {
            connection.execute_batch(schema::DROP_JOBS_RECENT_TABLE)?;
        }
        connection.execute_batch(schema::CREATE_JOBS_RECENT_TABLE)?;
        let watchlists_table: Option<String> = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'watchlists'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if watchlists_table
            .as_deref()
            .is_some_and(|sql| !sql.contains("UNIQUE(watchlist"))
        {
            connection.execute_batch("DROP TABLE watchlists")?;
        }
        connection.execute_batch(schema::CREATE_WATCHLISTS_TABLE)?;
        for statement in schema::ALL_TRIGGER_STATEMENTS {
            let _ = connection.execute_batch(statement);
        }
        for statement in schema::ALL_INDEX_STATEMENTS {
            let _ = connection.execute_batch(statement);
        }
        for statement in schema::ALL_VIEW_STATEMENTS {
            let _ = connection.execute_batch(statement);
        }
        connection.execute_batch(schema::DELETE_JOBS_RECENT_STALE)?;
        Ok(())
    }

    pub fn insert_jobs(&self, jobs: &[Job]) -> Result<()> {
        let mut connection = self.connect()?;
        self.insert_jobs_connection(&mut connection, jobs)
    }

    pub fn insert_jobs_connection(&self, connection: &mut Connection, jobs: &[Job]) -> Result<()> {
        let transaction = connection.transaction()?;
        {
            let columns = JOB_COLUMNS.join(",");
            let placeholders = (0..JOB_COLUMNS.len())
                .map(|_| "?")
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!("INSERT OR IGNORE INTO jobs ({columns}) VALUES ({placeholders})");
            let mut statement = transaction.prepare(&sql)?;
            for job in jobs {
                let values = column_values(job);
                statement.execute(rusqlite::params_from_iter(values))?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn read_jobs(&self) -> Result<Vec<Job>> {
        let connection = self.connect()?;
        read_jobs(&connection, "jobs", None)
    }

    pub fn read_recent_jobs(&self) -> Result<Vec<Job>> {
        let connection = self.connect()?;
        read_jobs(&connection, "jobs_recent", None)
    }

    pub fn read_job_summaries(&self) -> Result<Vec<Job>> {
        let connection = self.connect()?;
        read_job_summaries(&connection, "jobs")
    }

    pub fn read_jobs_for_company(&self, company: &str) -> Result<Vec<Job>> {
        let connection = self.connect()?;
        read_jobs(
            &connection,
            "jobs",
            Some(("company = ?1", vec![company.to_string()])),
        )
    }

    pub fn delete_jobs(&self, global_ids: &[String]) -> Result<()> {
        let mut connection = self.connect()?;
        let transaction = connection.transaction()?;
        for id in global_ids {
            transaction.execute("DELETE FROM jobs WHERE global_id = ?1", params![id])?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn read_tables(&self, table: &str) -> Result<Vec<HashMap<String, Option<String>>>> {
        let allowed = ["ats", "companies", "jobs", "jobs_recent", "watchlists"];
        if !allowed.contains(&table) {
            return Err(AppError::InvalidInput(format!("unknown table {table}")));
        }
        let connection = self.connect()?;
        let columns: Vec<String> = connection
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))?
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(std::result::Result::ok)
            .collect();
        let sql = format!("SELECT * FROM \"{table}\"");
        let mut statement = connection.prepare(&sql)?;
        let mut rows = Vec::new();
        let mut cursor = statement.query([])?;
        while let Some(row) = cursor.next()? {
            let mut map = HashMap::new();
            for (index, column) in columns.iter().enumerate() {
                let value: rusqlite::types::Value = row.get(index)?;
                let text = match value {
                    rusqlite::types::Value::Null => None,
                    rusqlite::types::Value::Integer(value) => Some(value.to_string()),
                    rusqlite::types::Value::Real(value) => Some(value.to_string()),
                    rusqlite::types::Value::Text(value) => Some(value),
                    rusqlite::types::Value::Blob(_) => None,
                };
                map.insert(column.clone(), text);
            }
            rows.push(map);
        }
        Ok(rows)
    }

    pub fn read_companies_by_ats(&self) -> Result<HashMap<AtsType, Vec<HashMap<String, String>>>> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(schema::SELECT_COMPANIES_ATS)?;
        let mut rows = statement.query([])?;
        let mut result: HashMap<AtsType, Vec<HashMap<String, String>>> = HashMap::new();
        while let Some(row) = rows.next()? {
            let ats_name: Option<String> = row.get(0)?;
            let name: Option<String> = row.get(1)?;
            let slug: Option<String> = row.get(2)?;
            let url: Option<String> = row.get(3)?;
            let Some(ats) = ats_name.as_deref().and_then(AtsType::parse) else {
                continue;
            };
            let slug = slug.unwrap_or_default();
            let mut entry = HashMap::new();
            entry.insert("name".to_string(), name.unwrap_or_default());
            entry.insert("slug".to_string(), slug.clone());
            entry.insert(
                "url".to_string(),
                url.filter(|value| !value.is_empty())
                    .unwrap_or_else(|| slug.clone()),
            );
            result.entry(ats).or_default().push(entry);
        }
        Ok(result)
    }

    pub fn read_unknown_ats(&self) -> Result<Vec<String>> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(schema::SELECT_COMPANIES_ATS)?;
        let mut rows = statement.query([])?;
        let mut unknown = Vec::new();
        while let Some(row) = rows.next()? {
            let ats_name: Option<String> = row.get(0)?;
            if let Some(name) = ats_name {
                if AtsType::parse(&name).is_none() {
                    unknown.push(name);
                }
            }
        }
        Ok(unknown)
    }

    pub fn insert_company(&self, ats: &str, name: &str, slug: &str, url: &str) -> Result<()> {
        let connection = self.connect()?;
        connection.execute(schema::INSERT_COMPANY, params![ats, name, slug, url])?;
        Ok(())
    }

    pub fn load_companies_from_parquet(&self, path: &Path) -> Result<usize> {
        let bytes = std::fs::read(path)?;
        self.load_companies_bytes(&bytes)
    }

    pub fn load_companies_bytes(&self, bytes: &[u8]) -> Result<usize> {
        let (columns, rows) = read_parquet_rows(bytes)?;
        let mut connection = self.connect()?;
        connection.execute_batch(schema::DELETE_COMPANIES)?;
        let transaction = connection.transaction()?;
        let placeholders = vec!["?"; columns.len()].join(",");
        let sql = format!(
            "INSERT OR IGNORE INTO companies ({}) VALUES ({placeholders})",
            columns
                .iter()
                .map(|column| format!("\"{column}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        let mut count = 0;
        {
            let mut statement = transaction.prepare(&sql)?;
            for row in rows {
                statement.execute(rusqlite::params_from_iter(row))?;
                count += 1;
            }
        }
        transaction.commit()?;
        Ok(count)
    }

    pub fn load_ats_bytes(&self, bytes: &[u8]) -> Result<usize> {
        let (columns, rows) = read_parquet_rows(bytes)?;
        if rows.is_empty() {
            return Err(AppError::InvalidInput(
                "ats seed parquet contains no rows".to_string(),
            ));
        }
        let allowed = ["ats", "name", "slug", "url", "raw"];
        let selected: Vec<(usize, &str)> = columns
            .iter()
            .enumerate()
            .filter_map(|(index, column)| {
                allowed
                    .iter()
                    .find(|name| **name == column.as_str())
                    .map(|name| (index, *name))
            })
            .collect();
        if selected.is_empty() {
            return Err(AppError::InvalidInput(
                "ats seed parquet has no recognized columns".to_string(),
            ));
        }
        let mut connection = self.connect()?;
        connection.execute_batch(schema::DELETE_ATS)?;
        let transaction = connection.transaction()?;
        {
            let column_names = selected
                .iter()
                .map(|(_, name)| *name)
                .collect::<Vec<_>>()
                .join(",");
            let placeholders = vec!["?"; selected.len()].join(",");
            let sql = format!("INSERT INTO ats ({column_names}) VALUES ({placeholders})");
            let mut statement = transaction.prepare(&sql)?;
            for row in &rows {
                let values: Vec<Option<String>> = selected
                    .iter()
                    .map(|(index, _)| row.get(*index).cloned().flatten())
                    .collect();
                statement.execute(rusqlite::params_from_iter(values))?;
            }
        }
        transaction.commit()?;
        Ok(rows.len())
    }

    pub fn load_ats_from_companies(&self) -> Result<usize> {
        let mut connection = self.connect()?;
        let transaction = connection.transaction()?;
        transaction.execute(schema::DELETE_ATS, [])?;
        transaction.execute(schema::INSERT_ATS_FROM_COMPANIES, [])?;
        transaction.commit()?;
        self.ats_count()
    }

    pub fn load_watchlists_dir(&self, directory: &Path) -> Result<usize> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(directory)?
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("parquet"))
            .collect();
        paths.sort();
        let mut sources = Vec::new();
        for path in paths {
            let source = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            sources.push((source, std::fs::read(path)?));
        }
        self.load_watchlists_bytes(&sources)
    }

    pub fn load_watchlists_bytes(&self, sources: &[(String, Vec<u8>)]) -> Result<usize> {
        let mut connection = self.connect()?;
        connection.execute_batch(schema::CLEAR_WATCHLISTS)?;
        let transaction = connection.transaction()?;
        let mut total = 0;
        for (source, bytes) in sources {
            let (columns, rows) = read_parquet_rows(bytes)?;
            let Some(name_index) = columns.iter().position(|column| column == "name") else {
                continue;
            };
            let column_index = |name: &str| columns.iter().position(|column| column == name);
            let slug_index = column_index("company_slug").or_else(|| column_index("ats_id"));
            let ats_index = column_index("ats_type").or_else(|| column_index("ats"));
            let mut seen_names = std::collections::HashSet::new();
            for row in rows {
                let Some(Some(name)) = row.get(name_index).cloned() else {
                    continue;
                };
                if name.is_empty() || !seen_names.insert(name.clone()) {
                    continue;
                }
                let explicit_slug = slug_index
                    .and_then(|index| row.get(index).cloned().flatten())
                    .filter(|value| !value.is_empty());
                let explicit_ats = ats_index
                    .and_then(|index| row.get(index).cloned().flatten())
                    .filter(|value| !value.is_empty());
                let entries: Vec<(String, String, String)> =
                    if explicit_slug.is_some() || explicit_ats.is_some() {
                        let slug = explicit_slug
                            .unwrap_or_default()
                            .split('/')
                            .next()
                            .unwrap_or_default()
                            .to_string();
                        vec![(explicit_ats.unwrap_or_default(), name, slug)]
                    } else {
                        let matches: Vec<(String, String, String)> = {
                            let mut statement =
                                transaction.prepare(schema::SELECT_COMPANIES_BY_NAME)?;
                            let rows = statement
                                .query_map(params![name], |row| {
                                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                                })?
                                .filter_map(std::result::Result::ok)
                                .collect();
                            rows
                        };
                        if matches.is_empty() {
                            vec![(String::new(), name, String::new())]
                        } else {
                            matches.into_iter().take(1).collect()
                        }
                    };
                for (ats, company_name, slug) in entries {
                    let inserted = transaction.execute(
                        schema::INSERT_WATCHLIST,
                        params![ats, company_name, slug, source],
                    )?;
                    total += inserted;
                }
            }
        }
        transaction.commit()?;
        Ok(total)
    }

    pub fn read_watchlists(&self, source: Option<&str>) -> Result<Vec<HashMap<String, String>>> {
        let connection = self.connect()?;
        let mut results = Vec::new();
        let mut push_rows = |statement: &mut rusqlite::Statement<'_>,
                             params: &[&dyn rusqlite::ToSql]|
         -> Result<()> {
            let mut rows = statement.query(params)?;
            while let Some(row) = rows.next()? {
                let mut map = HashMap::new();
                map.insert("ats".to_string(), row.get::<_, String>(0)?);
                map.insert("company_name".to_string(), row.get::<_, String>(1)?);
                map.insert("company_slug".to_string(), row.get::<_, String>(2)?);
                map.insert("watchlist".to_string(), row.get::<_, String>(3)?);
                map.insert("created_at".to_string(), row.get::<_, String>(4)?);
                results.push(map);
            }
            Ok(())
        };
        if let Some(source) = source {
            let mut statement = connection.prepare(schema::SELECT_WATCHLISTS_BY_SOURCE)?;
            push_rows(&mut statement, &[&source])?;
        } else {
            let mut statement = connection.prepare(schema::SELECT_WATCHLISTS)?;
            push_rows(&mut statement, &[])?;
        }
        Ok(results)
    }

    pub fn read_watchlist_sources(&self) -> Result<Vec<String>> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(schema::SELECT_DISTINCT_SOURCES)?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        Ok(rows.filter_map(std::result::Result::ok).collect())
    }

    pub fn prune_unwatched_companies(&self, dry_run: bool) -> Result<usize> {
        let connection = self.connect()?;
        let watchlist_count: i64 =
            connection.query_row(schema::SELECT_WATCHLISTS_COUNT, [], |row| row.get(0))?;
        if watchlist_count == 0 && !dry_run {
            return Ok(0);
        }
        let count: i64 =
            connection.query_row(schema::SELECT_UNWATCHED_COMPANIES_COUNT, [], |row| {
                row.get(0)
            })?;
        if count > 0 && !dry_run {
            connection.execute_batch(schema::DELETE_UNWATCHED_COMPANIES)?;
        }
        Ok(count as usize)
    }

    pub fn clear_jobs(&self) -> Result<usize> {
        let mut connection = self.connect()?;
        let transaction = connection.transaction()?;
        let removed = transaction.execute(schema::DELETE_JOBS, [])?;
        transaction.execute(schema::DELETE_JOBS_RECENT, [])?;
        transaction.commit()?;
        Ok(removed)
    }

    pub fn dump_jobs_recent(&self, parquet_dir: &Path) -> Result<usize> {
        let connection = self.connect()?;
        connection.execute_batch(schema::DELETE_JOBS_RECENT_STALE)?;
        let jobs = read_jobs(&connection, "jobs_recent", None)?;
        write_jobs_parquet(&parquet_dir.join("jobs_recent.parquet"), &jobs)?;
        Ok(jobs.len())
    }

    pub fn dump_companies(&self, parquet_dir: &Path) -> Result<usize> {
        let rows = self.read_tables("companies")?;
        let columns = vec![
            "ats".to_string(),
            "name".to_string(),
            "slug".to_string(),
            "url".to_string(),
            "raw".to_string(),
        ];
        write_string_table_parquet(&parquet_dir.join("companies.parquet"), &columns, &rows)?;
        Ok(rows.len())
    }

    pub fn dump_watchlists(&self, parquet_dir: &Path) -> Result<usize> {
        let rows = self.read_tables("watchlists")?;
        let columns = vec![
            "ats".to_string(),
            "company_name".to_string(),
            "company_slug".to_string(),
            "watchlist".to_string(),
            "created_at".to_string(),
        ];
        write_string_table_parquet(&parquet_dir.join("watchlists.parquet"), &columns, &rows)?;
        Ok(rows.len())
    }

    pub fn dump_jobs_by_ats(
        &self,
        parquet_dir: &Path,
        ats_filter: Option<&[String]>,
    ) -> Result<usize> {
        let connection = self.connect()?;
        let ats_types: Vec<String> = match ats_filter {
            Some(values) => values.to_vec(),
            None => {
                let mut statement = connection.prepare(schema::SELECT_DISTINCT_ATS_TYPES)?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                rows.filter_map(std::result::Result::ok).collect()
            }
        };
        let mut total = 0;
        for ats_type in ats_types {
            let jobs = read_jobs(
                &connection,
                "jobs",
                Some(("ats_type = ?1", vec![ats_type.clone()])),
            )?;
            if jobs.is_empty() {
                continue;
            }
            let slug = ats_type
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            let slug = slug.trim_matches('-').to_string();
            write_jobs_parquet(
                &parquet_dir
                    .join("jobs_by_ats")
                    .join(format!("{slug}.parquet")),
                &jobs,
            )?;
            total += jobs.len();
        }
        Ok(total)
    }

    pub fn dump_jobs_by_company(
        &self,
        parquet_dir: &Path,
        companies: Option<&[String]>,
    ) -> Result<usize> {
        let connection = self.connect()?;
        let names: Vec<String> = match companies {
            Some(values) => values.to_vec(),
            None => {
                let mut statement = connection.prepare(schema::SELECT_DISTINCT_COMPANIES)?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                rows.filter_map(std::result::Result::ok).collect()
            }
        };
        let mut total = 0;
        for company in names {
            let jobs = read_jobs(
                &connection,
                "jobs",
                Some(("company = ?1", vec![company.clone()])),
            )?;
            if jobs.is_empty() {
                continue;
            }
            let slug = company
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>();
            let slug = slug.trim_matches('-').to_string();
            let slug = if slug.is_empty() {
                "unknown".to_string()
            } else {
                slug
            };
            write_jobs_parquet(
                &parquet_dir
                    .join("jobs_by_company")
                    .join(format!("{slug}.parquet")),
                &jobs,
            )?;
            total += jobs.len();
        }
        Ok(total)
    }

    pub fn dump_watchlist_jobs(&self, parquet_dir: &Path, source: &str) -> Result<usize> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(schema::SELECT_WATCHLISTS_BY_SOURCE)?;
        let companies: Vec<String> = statement
            .query_map(params![source], |row| row.get::<_, String>(1))?
            .filter_map(std::result::Result::ok)
            .collect();
        if companies.is_empty() {
            return Ok(0);
        }
        let mut jobs = Vec::new();
        for company in companies {
            jobs.extend(read_jobs(
                &connection,
                "jobs",
                Some(("company = ?1", vec![company])),
            )?);
        }
        write_jobs_parquet(
            &parquet_dir
                .join("jobs_by_watchlist")
                .join(format!("{source}.parquet")),
            &jobs,
        )?;
        Ok(jobs.len())
    }

    pub fn read_watchlist_entries(&self, source: Option<&str>) -> Result<Vec<WatchListEntry>> {
        let rows = self.read_watchlists(source)?;
        Ok(rows
            .into_iter()
            .map(|row| WatchListEntry {
                ats: row.get("ats").cloned().unwrap_or_default(),
                company_name: row.get("company_name").cloned().unwrap_or_default(),
                company_slug: row.get("company_slug").cloned().unwrap_or_default(),
                notes: row.get("watchlist").cloned().unwrap_or_default(),
                created_at: row.get("created_at").cloned(),
            })
            .collect())
    }

    pub fn job_count(&self) -> Result<usize> {
        let connection = self.connect()?;
        let count: i64 = connection.query_row(schema::SELECT_JOBS_COUNT, [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn recent_job_count(&self) -> Result<usize> {
        let connection = self.connect()?;
        let count: i64 =
            connection.query_row(schema::SELECT_JOBS_RECENT_COUNT, [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn company_count(&self) -> Result<usize> {
        let connection = self.connect()?;
        let count: i64 =
            connection.query_row(schema::SELECT_COMPANIES_COUNT, [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn ats_count(&self) -> Result<usize> {
        let connection = self.connect()?;
        let count: i64 = connection.query_row(schema::SELECT_ATS_COUNT, [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn watchlist_count(&self) -> Result<usize> {
        let connection = self.connect()?;
        let count: i64 =
            connection.query_row(schema::SELECT_WATCHLISTS_COUNT, [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(schema::SELECT_APP_META)?;
        let mut rows = statement.query(params![key])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        let connection = self.connect()?;
        connection.execute(schema::UPSERT_APP_META, params![key, value])?;
        Ok(())
    }
}

fn column_values(job: &Job) -> Vec<Option<String>> {
    JOB_COLUMNS
        .iter()
        .map(|column| job_column_value(job, column))
        .collect()
}

fn read_job_summaries(connection: &Connection, table: &str) -> Result<Vec<Job>> {
    let sql = format!(
        "SELECT global_id, url, title, company, ats_type, ats_id, location, country_iso, region, \
         is_remote, salary_currency, salary_period, salary_summary, salary_min, salary_max, \
         employment_type, department, requisition_id, posted_at, team, apply_url, commitment, \
         workplace_type, locations, lat, lon, experience, application_deadline, \
         source_created_at, source_updated_at, company_website, fetched_at FROM \"{table}\""
    );
    let mut statement = connection.prepare(&sql)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Job> {
        let ats_type = row
            .get::<_, Option<String>>(4)?
            .as_deref()
            .and_then(AtsType::parse)
            .unwrap_or(AtsType::Custom);
        let mut job = Job {
            global_id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            url: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            company: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            ats_type,
            ats_id: row.get(5)?,
            location: row.get(6)?,
            country_iso: row.get(7)?,
            region: row.get(8)?,
            is_remote: row.get::<_, Option<i64>>(9)?.map(|value| value != 0),
            salary_currency: row.get(10)?,
            salary_period: row.get(11)?,
            salary_summary: row.get(12)?,
            salary_min: row.get(13)?,
            salary_max: row.get(14)?,
            employment_type: row.get(15)?,
            department: row.get(16)?,
            requisition_id: row.get(17)?,
            description: None,
            posted_at: row.get(18)?,
            fetched_at: row.get(31)?,
            language: None,
            raw: None,
            team: row.get(19)?,
            apply_url: row.get(20)?,
            commitment: row.get(21)?,
            workplace_type: row.get(22)?,
            locations: row
                .get::<_, Option<String>>(23)?
                .and_then(|value| serde_json::from_str(&value).ok()),
            lat: row.get(24)?,
            lon: row.get(25)?,
            experience: row.get(26)?,
            application_deadline: row.get(27)?,
            source_created_at: row.get(28)?,
            source_updated_at: row.get(29)?,
            company_website: row.get(30)?,
        };
        if job.global_id.is_empty() {
            job.finalize();
        }
        Ok(job)
    };
    let jobs = statement
        .query_map([], map_row)?
        .filter_map(std::result::Result::ok)
        .collect();
    Ok(jobs)
}

fn read_jobs(
    connection: &Connection,
    table: &str,
    condition: Option<(&str, Vec<String>)>,
) -> Result<Vec<Job>> {
    let columns = JOB_COLUMNS
        .iter()
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(",");
    let sql = match &condition {
        Some((clause, _)) => format!("SELECT {columns} FROM \"{table}\" WHERE {clause}"),
        None => format!("SELECT {columns} FROM \"{table}\""),
    };
    let mut statement = connection.prepare(&sql)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Job> {
        let raw: Option<String> = row.get(22)?;
        let ats_type = row
            .get::<_, Option<String>>(4)?
            .as_deref()
            .and_then(AtsType::parse)
            .unwrap_or(AtsType::Custom);
        let mut job = Job {
            global_id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            url: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
            title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            company: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            ats_type,
            ats_id: row.get(5)?,
            location: row.get(6)?,
            country_iso: row.get(7)?,
            region: row.get(8)?,
            is_remote: row.get::<_, Option<i64>>(9)?.map(|value| value != 0),
            salary_currency: row.get(10)?,
            salary_period: row.get(11)?,
            salary_summary: row.get(12)?,
            salary_min: row.get(13)?,
            salary_max: row.get(14)?,
            employment_type: row.get(15)?,
            department: row.get(16)?,
            requisition_id: row.get(17)?,
            description: row.get(18)?,
            posted_at: row.get(19)?,
            fetched_at: row.get(20)?,
            language: row.get(21)?,
            raw: raw.and_then(|value| serde_json::from_str::<Value>(&value).ok()),
            team: row.get(23)?,
            apply_url: row.get(24)?,
            commitment: row.get(25)?,
            workplace_type: row.get(26)?,
            locations: row
                .get::<_, Option<String>>(27)?
                .and_then(|value| serde_json::from_str(&value).ok()),
            lat: row.get(28)?,
            lon: row.get(29)?,
            experience: row.get(30)?,
            application_deadline: row.get(31)?,
            source_created_at: row.get(32)?,
            source_updated_at: row.get(33)?,
            company_website: row.get(34)?,
        };
        if job.global_id.is_empty() {
            job.finalize();
        }
        Ok(job)
    };
    let jobs = match condition {
        Some((_, values)) => statement
            .query_map(rusqlite::params_from_iter(values), map_row)?
            .filter_map(std::result::Result::ok)
            .collect(),
        None => statement
            .query_map([], map_row)?
            .filter_map(std::result::Result::ok)
            .collect(),
    };
    Ok(jobs)
}

impl TryFrom<HashMap<String, Option<String>>> for Job {
    type Error = AppError;

    fn try_from(row: HashMap<String, Option<String>>) -> Result<Self> {
        let get = |key: &str| row.get(key).cloned().flatten();
        let ats_type = get("ats_type")
            .as_deref()
            .and_then(AtsType::parse)
            .unwrap_or(AtsType::Custom);
        let mut job = Job {
            global_id: get("global_id").unwrap_or_default(),
            url: get("url").unwrap_or_default(),
            title: get("title").unwrap_or_default(),
            company: get("company").unwrap_or_default(),
            ats_type,
            ats_id: get("ats_id"),
            location: get("location"),
            country_iso: get("country_iso"),
            region: get("region"),
            is_remote: get("is_remote").map(|value| matches!(value.as_str(), "1" | "true")),
            salary_currency: get("salary_currency"),
            salary_period: get("salary_period"),
            salary_summary: get("salary_summary"),
            salary_min: get("salary_min").and_then(|value| value.parse().ok()),
            salary_max: get("salary_max").and_then(|value| value.parse().ok()),
            employment_type: get("employment_type"),
            department: get("department"),
            requisition_id: get("requisition_id"),
            description: get("description"),
            posted_at: get("posted_at"),
            fetched_at: get("fetched_at"),
            language: get("language"),
            raw: get("raw").and_then(|value| serde_json::from_str(&value).ok()),
            team: get("team"),
            apply_url: get("apply_url"),
            commitment: get("commitment"),
            workplace_type: get("workplace_type"),
            locations: get("locations").and_then(|value| serde_json::from_str(&value).ok()),
            lat: get("lat").and_then(|value| value.parse().ok()),
            lon: get("lon").and_then(|value| value.parse().ok()),
            experience: get("experience"),
            application_deadline: get("application_deadline"),
            source_created_at: get("source_created_at"),
            source_updated_at: get("source_updated_at"),
            company_website: get("company_website"),
        };
        if job.global_id.is_empty() {
            job.finalize();
        }
        Ok(job)
    }
}

impl From<Company> for HashMap<String, String> {
    fn from(company: Company) -> Self {
        let mut map = HashMap::new();
        map.insert("ats".to_string(), company.ats.as_str().to_string());
        map.insert("name".to_string(), company.name);
        map.insert("slug".to_string(), company.slug);
        map.insert("url".to_string(), company.careers_url.unwrap_or_default());
        map
    }
}
