// Copyright (C) 2026 Ryan Dewsnap
// SPDX-License-Identifier: AGPL-3.0-or-later

use super::{Cell, DbResult, Row, Value};
use sqlx::postgres::{PgArguments, PgPool, PgPoolOptions, PgRow};
use sqlx::query::Query;
use sqlx::{AssertSqlSafe, Column, Postgres as Pg, Row as _, SqlSafeStr, TypeInfo};
use sqlx_core::migrate::{Migration, MigrationType, Migrator};
use std::borrow::Cow;

const MIGRATIONS: &[(i64, &str, &str)] = &[
    (1, "accounts", include_str!("../../migrations/postgres/0001_accounts.sql")),
    (2, "invites", include_str!("../../migrations/postgres/0002_invites.sql")),
    (3, "notes_meetings", include_str!("../../migrations/postgres/0003_notes_meetings.sql")),
    (4, "glossary", include_str!("../../migrations/postgres/0004_glossary.sql")),
    // Version 5 is retired; number new migrations from 6.
    (6, "team_snippets", include_str!("../../migrations/postgres/0006_team_snippets.sql")),
    // Versions 7, 8 and 9 are held for the hosted service; number new migrations from 11.
    (10, "word_pack_choices", include_str!("../../migrations/postgres/0010_word_pack_choices.sql")),
];

pub struct Postgres {
    pool: PgPool,
}

impl Postgres {
    pub async fn connect(url: &str) -> DbResult<Self> {
        let pool = PgPoolOptions::new().max_connections(16).connect(url).await?;
        let migrations = MIGRATIONS
            .iter()
            .map(|(version, name, sql)| {
                Migration::new(*version, Cow::Borrowed(*name), MigrationType::Simple, AssertSqlSafe(*sql).into_sql_str(), false)
            })
            .collect();
        // Builds before the word pack migration moved to version 10 recorded it
        // as 9. The SQL is the same, so only the version number changes.
        sqlx::query(
            "DO $$ BEGIN
                IF to_regclass('_sqlx_migrations') IS NOT NULL THEN
                    UPDATE _sqlx_migrations SET version = 10 WHERE version = 9 AND description = 'word_pack_choices';
                END IF;
            END $$",
        )
        .execute(&pool)
        .await?;
        // Older databases have the retired version 5 recorded as applied.
        let mut migrator = Migrator::with_migrations(migrations);
        migrator.set_ignore_missing(true);
        migrator.run(&pool).await?;
        Ok(Postgres { pool })
    }

    pub async fn query(&self, sql: &str, args: Vec<Value>) -> DbResult<Vec<Row>> {
        let rows = bind(sqlx::query(AssertSqlSafe(sql.to_string())), args).fetch_all(&self.pool).await?;
        rows.iter().map(decode).collect()
    }

    pub async fn transaction(&self, stmts: Vec<(String, Vec<Value>)>, must_change: Vec<usize>) -> DbResult<Vec<u64>> {
        // Dropping `tx` without committing rolls it back.
        let mut tx = self.pool.begin().await?;
        let mut changed = Vec::with_capacity(stmts.len());
        for (i, (sql, args)) in stmts.into_iter().enumerate() {
            let n = bind(sqlx::query(AssertSqlSafe(sql)), args).execute(&mut *tx).await?.rows_affected();
            if n == 0 && must_change.contains(&i) {
                return Err(super::DbError::NothingChanged(i));
            }
            changed.push(n);
        }
        tx.commit().await?;
        Ok(changed)
    }
}

fn bind(mut q: Query<'_, Pg, PgArguments>, args: Vec<Value>) -> Query<'_, Pg, PgArguments> {
    for arg in args {
        q = match arg {
            Value::Int(v) => q.bind(v),
            Value::Text(v) => q.bind(v),
        };
    }
    q
}

fn decode(row: &PgRow) -> DbResult<Row> {
    let mut cells = Vec::with_capacity(row.columns().len());
    for (i, col) in row.columns().iter().enumerate() {
        let cell = match col.type_info().name() {
            "INT8" => row.try_get::<Option<i64>, _>(i)?.map(Cell::Int),
            "INT4" => row.try_get::<Option<i32>, _>(i)?.map(|v| Cell::Int(v.into())),
            "INT2" => row.try_get::<Option<i16>, _>(i)?.map(|v| Cell::Int(v.into())),
            "BOOL" => row.try_get::<Option<bool>, _>(i)?.map(|v| Cell::Int(v.into())),
            "FLOAT4" => row.try_get::<Option<f32>, _>(i)?.map(|v| Cell::Real(v.into())),
            "FLOAT8" => row.try_get::<Option<f64>, _>(i)?.map(Cell::Real),
            _ => row.try_get::<Option<String>, _>(i)?.map(Cell::Text),
        };
        cells.push(cell.unwrap_or(Cell::Null));
    }
    Ok(Row(cells))
}
