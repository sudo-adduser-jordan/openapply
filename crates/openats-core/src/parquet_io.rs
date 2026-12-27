use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, BooleanArray, Float64Array, RecordBatch, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::util::display::array_value_to_string;
use bytes::Bytes;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::Compression;
use parquet::file::properties::WriterProperties;

use crate::error::{AppError, Result};
use crate::models::{AtsType, Job};

pub const JOB_COLUMNS: &[&str] = &[
    "global_id",
    "url",
    "title",
    "company",
    "ats_type",
    "ats_id",
    "location",
    "country_iso",
    "region",
    "is_remote",
    "salary_currency",
    "salary_period",
    "salary_summary",
    "salary_min",
    "salary_max",
    "employment_type",
    "department",
    "requisition_id",
    "description",
    "posted_at",
    "fetched_at",
    "language",
    "raw",
    "team",
    "apply_url",
    "commitment",
    "workplace_type",
    "locations",
    "lat",
    "lon",
    "experience",
    "application_deadline",
    "source_created_at",
    "source_updated_at",
    "company_website",
];

pub fn read_parquet_rows(data: &[u8]) -> Result<(Vec<String>, Vec<Vec<Option<String>>>)> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(Bytes::copy_from_slice(data))?;
    let reader = builder.build()?;
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    for batch in reader {
        let batch = batch?;
        if columns.is_empty() {
            columns = batch
                .schema()
                .fields()
                .iter()
                .map(|field| field.name().clone())
                .collect();
        }
        for row_index in 0..batch.num_rows() {
            let mut row = Vec::with_capacity(columns.len());
            for column_index in 0..batch.num_columns() {
                let column = batch.column(column_index);
                if column.is_null(row_index) {
                    row.push(None);
                } else {
                    row.push(array_value_to_string(column.as_ref(), row_index).ok());
                }
            }
            rows.push(row);
        }
    }
    Ok((columns, rows))
}

pub fn job_column_value(job: &Job, column: &str) -> Option<String> {
    match column {
        "global_id" => non_empty(job.global_id.clone()),
        "url" => non_empty(job.url.clone()),
        "title" => non_empty(job.title.clone()),
        "company" => non_empty(job.company.clone()),
        "ats_type" => Some(job.ats_type.as_str().to_string()),
        "ats_id" => job.ats_id.clone(),
        "location" => job.location.clone(),
        "country_iso" => job.country_iso.clone(),
        "region" => job.region.clone(),
        "is_remote" => job
            .is_remote
            .map(|value| if value { "1" } else { "0" }.to_string()),
        "salary_currency" => job.salary_currency.clone(),
        "salary_period" => job.salary_period.clone(),
        "salary_summary" => job.salary_summary.clone(),
        "salary_min" => job.salary_min.map(|value| value.to_string()),
        "salary_max" => job.salary_max.map(|value| value.to_string()),
        "employment_type" => job.employment_type.clone(),
        "department" => job.department.clone(),
        "requisition_id" => job.requisition_id.clone(),
        "description" => job.description.clone(),
        "posted_at" => job.posted_at.clone(),
        "fetched_at" => job.fetched_at.clone(),
        "language" => job.language.clone(),
        "raw" => job.raw.as_ref().map(|value| value.to_string()),
        "team" => job.team.clone(),
        "apply_url" => job.apply_url.clone(),
        "commitment" => job.commitment.clone(),
        "workplace_type" => job.workplace_type.clone(),
        "locations" => job
            .locations
            .as_ref()
            .and_then(|value| serde_json::to_string(value).ok()),
        "lat" => job.lat.map(|value| value.to_string()),
        "lon" => job.lon.map(|value| value.to_string()),
        "experience" => job.experience.clone(),
        "application_deadline" => job.application_deadline.clone(),
        "source_created_at" => job.source_created_at.clone(),
        "source_updated_at" => job.source_updated_at.clone(),
        "company_website" => job.company_website.clone(),
        _ => None,
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

pub fn jobs_from_parquet(data: &[u8]) -> Result<Vec<Job>> {
    let (columns, rows) = read_parquet_rows(data)?;
    let index = |name: &str| columns.iter().position(|column| column == name);
    let mut jobs = Vec::with_capacity(rows.len());
    for row in rows {
        let get = |name: &str| index(name).and_then(|i| row.get(i).cloned().flatten());
        let ats_name = get("ats_type").unwrap_or_default();
        let ats_type = AtsType::parse(&ats_name).unwrap_or(AtsType::Custom);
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
            is_remote: get("is_remote").map(|v| matches!(v.as_str(), "true" | "1" | "True")),
            salary_currency: get("salary_currency"),
            salary_period: get("salary_period"),
            salary_summary: get("salary_summary"),
            salary_min: get("salary_min").and_then(|v| v.parse().ok()),
            salary_max: get("salary_max").and_then(|v| v.parse().ok()),
            employment_type: get("employment_type"),
            department: get("department"),
            requisition_id: get("requisition_id"),
            description: get("description"),
            posted_at: get("posted_at"),
            fetched_at: get("fetched_at"),
            language: get("language"),
            raw: get("raw").and_then(|v| serde_json::from_str(&v).ok()),
            team: get("team"),
            apply_url: get("apply_url"),
            commitment: get("commitment"),
            workplace_type: get("workplace_type"),
            locations: get("locations").and_then(|v| serde_json::from_str(&v).ok()),
            lat: get("lat").and_then(|v| v.parse().ok()),
            lon: get("lon").and_then(|v| v.parse().ok()),
            experience: get("experience"),
            application_deadline: get("application_deadline"),
            source_created_at: get("source_created_at"),
            source_updated_at: get("source_updated_at"),
            company_website: get("company_website"),
        };
        if job.global_id.is_empty() {
            job.finalize();
        }
        jobs.push(job);
    }
    Ok(jobs)
}

pub fn write_jobs_parquet(path: &Path, jobs: &[Job]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let fields = vec![
        Field::new("global_id", DataType::Utf8, false),
        Field::new("url", DataType::Utf8, false),
        Field::new("title", DataType::Utf8, false),
        Field::new("company", DataType::Utf8, false),
        Field::new("ats_type", DataType::Utf8, false),
        Field::new("ats_id", DataType::Utf8, true),
        Field::new("location", DataType::Utf8, true),
        Field::new("country_iso", DataType::Utf8, true),
        Field::new("region", DataType::Utf8, true),
        Field::new("is_remote", DataType::Boolean, true),
        Field::new("salary_currency", DataType::Utf8, true),
        Field::new("salary_period", DataType::Utf8, true),
        Field::new("salary_summary", DataType::Utf8, true),
        Field::new("salary_min", DataType::Float64, true),
        Field::new("salary_max", DataType::Float64, true),
        Field::new("employment_type", DataType::Utf8, true),
        Field::new("department", DataType::Utf8, true),
        Field::new("requisition_id", DataType::Utf8, true),
        Field::new("description", DataType::Utf8, true),
        Field::new("posted_at", DataType::Utf8, true),
        Field::new("fetched_at", DataType::Utf8, true),
        Field::new("language", DataType::Utf8, true),
        Field::new("raw", DataType::Utf8, true),
        Field::new("team", DataType::Utf8, true),
        Field::new("apply_url", DataType::Utf8, true),
        Field::new("commitment", DataType::Utf8, true),
        Field::new("workplace_type", DataType::Utf8, true),
        Field::new("locations", DataType::Utf8, true),
        Field::new("lat", DataType::Float64, true),
        Field::new("lon", DataType::Float64, true),
        Field::new("experience", DataType::Utf8, true),
        Field::new("application_deadline", DataType::Utf8, true),
        Field::new("source_created_at", DataType::Utf8, true),
        Field::new("source_updated_at", DataType::Utf8, true),
        Field::new("company_website", DataType::Utf8, true),
    ];
    let schema = Arc::new(Schema::new(fields));
    let string_column = |getter: &dyn Fn(&Job) -> Option<String>| -> ArrayRef {
        Arc::new(StringArray::from(
            jobs.iter().map(|job| getter(job)).collect::<Vec<_>>(),
        ))
    };
    let columns: Vec<ArrayRef> = vec![
        string_column(&|job| Some(job.global_id.clone())),
        string_column(&|job| Some(job.url.clone())),
        string_column(&|job| Some(job.title.clone())),
        string_column(&|job| Some(job.company.clone())),
        string_column(&|job| Some(job.ats_type.as_str().to_string())),
        string_column(&|job| job.ats_id.clone()),
        string_column(&|job| job.location.clone()),
        string_column(&|job| job.country_iso.clone()),
        string_column(&|job| job.region.clone()),
        Arc::new(BooleanArray::from(
            jobs.iter().map(|job| job.is_remote).collect::<Vec<_>>(),
        )),
        string_column(&|job| job.salary_currency.clone()),
        string_column(&|job| job.salary_period.clone()),
        string_column(&|job| job.salary_summary.clone()),
        Arc::new(Float64Array::from(
            jobs.iter().map(|job| job.salary_min).collect::<Vec<_>>(),
        )),
        Arc::new(Float64Array::from(
            jobs.iter().map(|job| job.salary_max).collect::<Vec<_>>(),
        )),
        string_column(&|job| job.employment_type.clone()),
        string_column(&|job| job.department.clone()),
        string_column(&|job| job.requisition_id.clone()),
        string_column(&|job| job.description.clone()),
        string_column(&|job| job.posted_at.clone()),
        string_column(&|job| job.fetched_at.clone()),
        string_column(&|job| job.language.clone()),
        string_column(&|job| job.raw.as_ref().map(|value| value.to_string())),
        string_column(&|job| job.team.clone()),
        string_column(&|job| job.apply_url.clone()),
        string_column(&|job| job.commitment.clone()),
        string_column(&|job| job.workplace_type.clone()),
        string_column(&|job| {
            job.locations
                .as_ref()
                .and_then(|value| serde_json::to_string(value).ok())
        }),
        Arc::new(Float64Array::from(
            jobs.iter().map(|job| job.lat).collect::<Vec<_>>(),
        )),
        Arc::new(Float64Array::from(
            jobs.iter().map(|job| job.lon).collect::<Vec<_>>(),
        )),
        string_column(&|job| job.experience.clone()),
        string_column(&|job| job.application_deadline.clone()),
        string_column(&|job| job.source_created_at.clone()),
        string_column(&|job| job.source_updated_at.clone()),
        string_column(&|job| job.company_website.clone()),
    ];
    let batch = RecordBatch::try_new(schema.clone(), columns)
        .map_err(|error| AppError::Other(error.to_string()))?;
    let file = std::fs::File::create(path)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties))?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

pub fn write_string_table_parquet(
    path: &Path,
    columns: &[String],
    rows: &[HashMap<String, Option<String>>],
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let fields: Vec<Field> = columns
        .iter()
        .map(|column| Field::new(column, DataType::Utf8, true))
        .collect();
    let schema = Arc::new(Schema::new(fields));
    let arrays: Vec<ArrayRef> = columns
        .iter()
        .map(|column| {
            let values: Vec<Option<String>> = rows
                .iter()
                .map(|row| row.get(column).cloned().flatten())
                .collect();
            Arc::new(StringArray::from(values)) as ArrayRef
        })
        .collect();
    let batch = RecordBatch::try_new(schema.clone(), arrays)
        .map_err(|error| AppError::Other(error.to_string()))?;
    let file = std::fs::File::create(path)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties))?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}
