use std::collections::HashSet;

use arrow::array::RecordBatch;
use arrow::util::display::array_value_to_string;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use crate::error::AppError;
use crate::models::{JobMarker, WatchlistCompany};

fn read_batches(data: &[u8]) -> Result<Vec<RecordBatch>, AppError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(Bytes::copy_from_slice(data))?;
    let reader = builder.build()?;
    let batches = reader.collect::<Result<Vec<_>, _>>()?;
    Ok(batches)
}

fn row_value(
    batch: &RecordBatch,
    indices: &[Option<usize>],
    slot: usize,
    row: usize,
) -> Option<String> {
    let index = indices[slot]?;
    let column = batch.column(index);
    if column.is_null(row) {
        return None;
    }
    array_value_to_string(column.as_ref(), row).ok()
}

fn column_indices(batch: &RecordBatch, names: &[&str]) -> Vec<Option<usize>> {
    let schema = batch.schema();
    names
        .iter()
        .map(|name| schema.index_of(name).ok())
        .collect()
}

fn optional_text(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

fn to_bool(value: Option<String>) -> Option<bool> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn to_number(value: Option<String>) -> Option<f64> {
    value?.trim().parse::<f64>().ok()
}

fn text_or_empty(value: Option<String>) -> String {
    value.unwrap_or_default()
}

const JOB_COLUMNS: &[&str] = &[
    "url",
    "title",
    "location",
    "company",
    "ats_id",
    "salary_currency",
    "salary_period",
    "salary_summary",
    "experience",
    "posted_at",
    "ats_type",
    "global_id",
    "is_remote",
    "salary_min",
    "salary_max",
    "department",
    "team",
    "employment_type",
    "requisition_id",
    "apply_url",
    "commitment",
    "country_iso",
    "region",
    "lat",
    "lon",
    "fetched_at",
];

const SLOT_URL: usize = 0;
const SLOT_TITLE: usize = 1;
const SLOT_LOCATION: usize = 2;
const SLOT_COMPANY: usize = 3;
const SLOT_ATS_ID: usize = 4;
const SLOT_SALARY_CURRENCY: usize = 5;
const SLOT_SALARY_PERIOD: usize = 6;
const SLOT_SALARY_SUMMARY: usize = 7;
const SLOT_EXPERIENCE: usize = 8;
const SLOT_POSTED_AT: usize = 9;
const SLOT_ATS_TYPE: usize = 10;
const SLOT_GLOBAL_ID: usize = 11;
const SLOT_IS_REMOTE: usize = 12;
const SLOT_SALARY_MIN: usize = 13;
const SLOT_SALARY_MAX: usize = 14;
const SLOT_DEPARTMENT: usize = 15;
const SLOT_TEAM: usize = 16;
const SLOT_EMPLOYMENT_TYPE: usize = 17;
const SLOT_REQUISITION_ID: usize = 18;
const SLOT_APPLY_URL: usize = 19;
const SLOT_COMMITMENT: usize = 20;
const SLOT_COUNTRY_ISO: usize = 21;
const SLOT_REGION: usize = 22;
const SLOT_LAT: usize = 23;
const SLOT_LON: usize = 24;
const SLOT_FETCHED_AT: usize = 25;

pub fn parse_jobs(data: &[u8]) -> Result<Vec<JobMarker>, AppError> {
    let batches = read_batches(data)?;
    let mut jobs = Vec::new();

    for batch in batches {
        let indices = column_indices(&batch, JOB_COLUMNS);
        for row in 0..batch.num_rows() {
            let get = |slot: usize| row_value(&batch, &indices, slot, row);
            let ats_id = text_or_empty(get(SLOT_ATS_ID));
            let url = text_or_empty(get(SLOT_URL));
            let id = if !ats_id.is_empty() {
                ats_id.clone()
            } else {
                url.clone()
            };

            jobs.push(JobMarker {
                url,
                title: text_or_empty(get(SLOT_TITLE)),
                location: text_or_empty(get(SLOT_LOCATION)),
                company: text_or_empty(get(SLOT_COMPANY)),
                ats_id,
                id,
                salary_currency: optional_text(get(SLOT_SALARY_CURRENCY)),
                salary_period: optional_text(get(SLOT_SALARY_PERIOD)),
                salary_summary: optional_text(get(SLOT_SALARY_SUMMARY)),
                experience: optional_text(get(SLOT_EXPERIENCE)),
                posted_at: optional_text(get(SLOT_POSTED_AT)),
                ats_type: optional_text(get(SLOT_ATS_TYPE)),
                global_id: optional_text(get(SLOT_GLOBAL_ID)),
                is_remote: to_bool(get(SLOT_IS_REMOTE)),
                salary_min: to_number(get(SLOT_SALARY_MIN)),
                salary_max: to_number(get(SLOT_SALARY_MAX)),
                department: optional_text(get(SLOT_DEPARTMENT)),
                team: optional_text(get(SLOT_TEAM)),
                employment_type: optional_text(get(SLOT_EMPLOYMENT_TYPE)),
                requisition_id: optional_text(get(SLOT_REQUISITION_ID)),
                apply_url: optional_text(get(SLOT_APPLY_URL)),
                commitment: optional_text(get(SLOT_COMMITMENT)),
                country_iso: optional_text(get(SLOT_COUNTRY_ISO)),
                region: optional_text(get(SLOT_REGION)),
                lat: to_number(get(SLOT_LAT)),
                lon: to_number(get(SLOT_LON)),
                fetched_at: optional_text(get(SLOT_FETCHED_AT)),
            });
        }
    }

    Ok(jobs)
}

const WATCHLIST_COLUMNS: &[&str] = &["name", "company_slug", "ats_id", "ats_type", "ats"];
const WATCHLIST_NAME: usize = 0;
const WATCHLIST_COMPANY_SLUG: usize = 1;
const WATCHLIST_ATS_ID: usize = 2;
const WATCHLIST_ATS_TYPE: usize = 3;
const WATCHLIST_ATS: usize = 4;

pub fn parse_watchlist(data: &[u8]) -> Result<(Vec<WatchlistCompany>, usize), AppError> {
    let batches = read_batches(data)?;
    let mut seen = HashSet::new();
    let mut companies = Vec::new();
    let mut total_rows = 0;

    for batch in batches {
        let indices = column_indices(&batch, WATCHLIST_COLUMNS);
        for row in 0..batch.num_rows() {
            total_rows += 1;
            let get = |slot: usize| row_value(&batch, &indices, slot, row);
            let name = text_or_empty(get(WATCHLIST_NAME));
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            let slug_source = optional_text(get(WATCHLIST_COMPANY_SLUG))
                .or_else(|| optional_text(get(WATCHLIST_ATS_ID)));
            let slug = slug_source
                .as_deref()
                .unwrap_or_default()
                .split('/')
                .next()
                .unwrap_or_default()
                .to_string();
            let ats = optional_text(get(WATCHLIST_ATS_TYPE))
                .or_else(|| optional_text(get(WATCHLIST_ATS)))
                .unwrap_or_default();
            companies.push(WatchlistCompany { name, slug, ats });
        }
    }

    Ok((companies, total_rows))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{BooleanArray, Float64Array, Int64Array, StringArray};
    use arrow::datatypes::{DataType, Field, Schema};
    use arrow::record_batch::RecordBatch;
    use parquet::arrow::ArrowWriter;

    use super::*;

    fn write_parquet(schema: Arc<Schema>, batch: RecordBatch) -> Vec<u8> {
        let mut buffer = Vec::new();
        let mut writer = ArrowWriter::try_new(&mut buffer, schema, None).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
        buffer
    }

    #[test]
    fn parses_job_rows_with_nulls_and_missing_columns() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("url", DataType::Utf8, true),
            Field::new("title", DataType::Utf8, true),
            Field::new("company", DataType::Utf8, true),
            Field::new("location", DataType::Utf8, true),
            Field::new("ats_id", DataType::Utf8, true),
            Field::new("posted_at", DataType::Utf8, true),
            Field::new("is_remote", DataType::Boolean, true),
            Field::new("salary_min", DataType::Float64, true),
            Field::new("salary_max", DataType::Int64, true),
            Field::new("salary_currency", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(vec![
                    Some("https://example.test/job"),
                    Some("https://example.test/other"),
                ])),
                Arc::new(StringArray::from(vec![Some("Engineer"), Some("Designer")])),
                Arc::new(StringArray::from(vec![Some("Acme"), Some("Globex")])),
                Arc::new(StringArray::from(vec![Some("Remote"), Some("Berlin")])),
                Arc::new(StringArray::from(vec![Some("abc"), None])),
                Arc::new(StringArray::from(vec![Some("2026-01-01T00:00:00Z"), None])),
                Arc::new(BooleanArray::from(vec![Some(true), None])),
                Arc::new(Float64Array::from(vec![Some(123.5), None])),
                Arc::new(Int64Array::from(vec![Some(150000), None])),
                Arc::new(StringArray::from(vec![Some("USD"), Some("")])),
            ],
        )
        .unwrap();

        let jobs = parse_jobs(&write_parquet(schema, batch)).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "abc");
        assert_eq!(jobs[0].title, "Engineer");
        assert_eq!(jobs[0].is_remote, Some(true));
        assert_eq!(jobs[0].salary_min, Some(123.5));
        assert_eq!(jobs[0].salary_max, Some(150000.0));
        assert_eq!(jobs[0].salary_currency.as_deref(), Some("USD"));
        assert_eq!(jobs[0].department, None);
        assert_eq!(jobs[1].id, "https://example.test/other");
        assert_eq!(jobs[1].posted_at, None);
        assert_eq!(jobs[1].salary_currency, None);
        assert_eq!(jobs[1].is_remote, None);
    }

    #[test]
    fn deduplicates_watchlists_and_keeps_total_rows() {
        let schema = Arc::new(Schema::new(vec![
            Field::new("name", DataType::Utf8, true),
            Field::new("company_slug", DataType::Utf8, true),
            Field::new("ats_type", DataType::Utf8, true),
            Field::new("ats", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(StringArray::from(vec![
                    Some("Acme"),
                    Some("Acme"),
                    Some("Globex"),
                    None,
                ])),
                Arc::new(StringArray::from(vec![
                    Some("acme/greenhouse"),
                    None,
                    Some("globex/lever"),
                    Some("x"),
                ])),
                Arc::new(StringArray::from(vec![
                    Some("greenhouse"),
                    Some("greenhouse"),
                    None,
                    Some("ashby"),
                ])),
                Arc::new(StringArray::from(vec![
                    None,
                    Some("lever"),
                    Some("lever"),
                    Some("lever"),
                ])),
            ],
        )
        .unwrap();

        let (companies, total) = parse_watchlist(&write_parquet(schema, batch)).unwrap();
        assert_eq!(total, 4);
        assert_eq!(companies.len(), 2);
        assert_eq!(companies[0].slug, "acme");
        assert_eq!(companies[0].ats, "greenhouse");
        assert_eq!(companies[1].ats, "lever");
    }
}
