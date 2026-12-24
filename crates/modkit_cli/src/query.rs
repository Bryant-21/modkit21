//! Report projection and filtering (`--fields`, `--where`, `--items`, `--limit`, ...).

use crate::error::CliError;
use crate::pyjson::{self, py_repr_str};
use regex::Regex;
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

#[derive(Default, Clone, Debug)]
pub struct ReportOptions {
    pub fields: Option<String>,
    pub where_: Vec<String>,
    pub items: Option<String>,
    pub limit: Option<u64>,
    pub offset: u64,
    pub count_only: bool,
    pub group_by: Option<String>,
    pub output: Option<String>,
}

pub fn query_options_active(o: &ReportOptions) -> bool {
    o.fields.as_deref().is_some_and(|s| !s.is_empty())
        || !o.where_.is_empty()
        || o.offset != 0
        || o.count_only
        || o.group_by.as_deref().is_some_and(|s| !s.is_empty())
        || o.items.as_deref().is_some_and(|s| !s.is_empty())
        || o.limit.is_some()
}

pub fn values_at<'a>(value: &'a Value, path: &str) -> Vec<&'a Value> {
    let path = path.replace("[]", ".*");
    let parts: Vec<&str> = if path.is_empty() { vec![] } else { path.split('.').collect() };
    walk(value, &parts)
}

fn walk<'a>(node: &'a Value, rest: &[&str]) -> Vec<&'a Value> {
    let Some((key, tail)) = rest.split_first() else { return vec![node] };
    match node {
        Value::Array(items) => {
            if !key.is_empty() && key.chars().all(|c| c.is_ascii_digit()) {
                return key.parse::<usize>().ok().and_then(|i| items.get(i)).map_or(vec![], |item| walk(item, tail));
            }
            let next = if *key == "*" { tail } else { rest };
            items.iter().flat_map(|item| walk(item, next)).collect()
        }
        Value::Object(map) => {
            if *key == "*" {
                map.values().flat_map(|item| walk(item, tail)).collect()
            } else {
                map.get(*key).map_or(vec![], |item| walk(item, tail))
            }
        }
        _ => vec![],
    }
}

pub struct Predicate {
    path: String,
    op: String,
    expected: Value,
}

pub fn parse_predicate(text: &str) -> Result<Predicate, CliError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\A(.+?)(!=|>=|<=|=|>|<|~)(.*)\z").unwrap());
    let Some(caps) = re.captures(text) else {
        return Err(CliError::bad_parameter(
            "--where",
            format!("Expected FIELD=VALUE (also !=, >=, <=, >, <, ~ glob): {text}"),
        ));
    };
    let raw = &caps[3];
    let expected = serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()));
    Ok(Predicate { path: caps[1].trim().to_string(), op: caps[2].to_string(), expected })
}

impl Predicate {
    fn test(&self, row: &Value) -> bool {
        let values = values_at(row, &self.path);
        if values.is_empty() {
            return false;
        }
        let matches = |v: &Value| -> bool {
            match self.op.as_str() {
                "~" => v
                    .as_str()
                    .is_some_and(|s| fnmatch(&s.to_lowercase(), &pyjson::py_str(&self.expected).to_lowercase())),
                "=" => py_eq(v, &self.expected),
                "!=" => !py_eq(v, &self.expected),
                op => py_ord(v, &self.expected).is_some_and(|o| match op {
                    ">" => o == Ordering::Greater,
                    "<" => o == Ordering::Less,
                    ">=" => o != Ordering::Less,
                    _ => o != Ordering::Greater,
                }),
            }
        };
        if self.op == "!=" { values.into_iter().all(matches) } else { values.into_iter().any(matches) }
    }
}

fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn int_value(v: &Value) -> Option<i128> {
    match v {
        Value::Bool(b) => Some(i128::from(*b)),
        Value::Number(n) => n.as_i64().map(i128::from).or_else(|| n.as_u64().map(i128::from)),
        _ => None,
    }
}

/// Python `==` on json-shaped values (1 == 1.0 == True).
fn py_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| py_eq(v, w)))
        }
        _ => match (int_value(a), int_value(b)) {
            (Some(x), Some(y)) => x == y,
            _ => matches!((as_number(a), as_number(b)), (Some(x), Some(y)) if x == y),
        },
    }
}

/// Python ordering; `None` is where Python raises TypeError.
fn py_ord(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::String(x), Value::String(y)) => Some(x.cmp(y)),
        (Value::Array(x), Value::Array(y)) => {
            for (p, q) in x.iter().zip(y) {
                if !py_eq(p, q) {
                    return py_ord(p, q);
                }
            }
            Some(x.len().cmp(&y.len()))
        }
        _ => match (int_value(a), int_value(b)) {
            (Some(x), Some(y)) => Some(x.cmp(&y)),
            _ => as_number(a)?.partial_cmp(&as_number(b)?),
        },
    }
}

/// `fnmatch.fnmatchcase`: `*`, `?`, `[seq]`, `[!seq]`.
pub fn fnmatch(text: &str, pattern: &str) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    go(&t, &p)
}

fn go(t: &[char], p: &[char]) -> bool {
    let Some((&pc, prest)) = p.split_first() else { return t.is_empty() };
    match pc {
        '*' => (0..=t.len()).any(|i| go(&t[i..], prest)),
        '?' => !t.is_empty() && go(&t[1..], prest),
        '[' => {
            let mut j = 1;
            if j < p.len() && p[j] == '!' {
                j += 1;
            }
            if j < p.len() && p[j] == ']' {
                j += 1;
            }
            while j < p.len() && p[j] != ']' {
                j += 1;
            }
            if j >= p.len() {
                return !t.is_empty() && t[0] == '[' && go(&t[1..], prest);
            }
            let negate = p[1] == '!';
            let set = &p[if negate { 2 } else { 1 }..j];
            let Some(&c) = t.first() else { return false };
            let mut hit = false;
            let mut k = 0;
            while k < set.len() {
                if k + 2 < set.len() && set[k + 1] == '-' {
                    hit |= set[k] <= c && c <= set[k + 2];
                    k += 3;
                } else {
                    hit |= set[k] == c;
                    k += 1;
                }
            }
            hit != negate && go(&t[1..], &p[j + 1..])
        }
        c => !t.is_empty() && t[0] == c && go(&t[1..], prest),
    }
}

fn project(row: &Value, fields: &[String]) -> Value {
    if fields.is_empty() {
        return row.clone();
    }
    let mut result = Map::new();
    for field in fields {
        let values = values_at(row, field);
        let value = match values.len() {
            0 => Value::Null,
            1 => values[0].clone(),
            _ => Value::Array(values.into_iter().cloned().collect()),
        };
        result.insert(field.clone(), value);
    }
    Value::Object(result)
}

pub fn select_rows(rows: &[Value], o: &ReportOptions) -> Result<Value, CliError> {
    let predicates = o.where_.iter().map(|p| parse_predicate(p)).collect::<Result<Vec<_>, _>>()?;
    let fields: Vec<String> = o
        .fields
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let group_by = o.group_by.as_deref().filter(|s| !s.is_empty());
    let offset = o.offset as usize;
    let mut selected: Vec<Value> = vec![];
    // Keyed by Python's sorted json.dumps text, which is also the group output order.
    let mut groups: BTreeMap<String, u64> = BTreeMap::new();
    let (mut total, mut matched) = (0usize, 0usize);
    for row in rows {
        total += 1;
        if !predicates.iter().all(|p| p.test(row)) {
            continue;
        }
        matched += 1;
        if let Some(group_by) = group_by {
            let values = values_at(row, group_by);
            let keys: BTreeSet<String> = if values.is_empty() {
                BTreeSet::from(["null".to_string()])
            } else {
                values.iter().map(|v| pyjson::dumps(v, &pyjson::DEFAULT_SORTED)).collect()
            };
            for key in keys {
                *groups.entry(key).or_default() += 1;
            }
        } else if !o.count_only && matched > offset && o.limit.is_none_or(|l| (selected.len() as u64) < l) {
            selected.push(project(row, &fields));
        }
    }
    let mut available = matched;
    if group_by.is_some() {
        let grouped: Vec<Value> = groups
            .iter()
            .map(|(key, count)| {
                json!({"value": serde_json::from_str::<Value>(key).unwrap_or(Value::Null), "count": count})
            })
            .collect();
        available = grouped.len();
        selected = if o.count_only {
            vec![]
        } else {
            let end = o.limit.map_or(grouped.len(), |l| offset.saturating_add(l as usize).min(grouped.len()));
            grouped.get(offset.min(end)..end).unwrap_or(&[]).to_vec()
        };
    }
    let has_more = !o.count_only && offset + selected.len() < available;
    let mut meta = Map::new();
    meta.insert("total".into(), json!(total));
    meta.insert("matched".into(), json!(matched));
    meta.insert("returned".into(), json!(selected.len()));
    meta.insert("offset".into(), json!(offset));
    meta.insert("limit".into(), json!(o.limit));
    meta.insert("truncated".into(), json!(has_more));
    meta.insert(
        "next_offset".into(),
        if has_more && !selected.is_empty() { json!(offset + selected.len()) } else { Value::Null },
    );
    if let Some(group_by) = group_by {
        meta.insert("groups".into(), json!(available));
        meta.insert("group_by".into(), json!(group_by));
    }
    Ok(json!({"data": selected, "meta": Value::Object(meta)}))
}

pub fn query_result(data: &Value, o: &ReportOptions, collection: Option<&str>) -> Result<Value, CliError> {
    let items = o.items.as_deref().filter(|s| !s.is_empty()).or(collection);
    let single;
    let rows: &[Value] = if let Some(items) = items {
        match values_at(data, items).as_slice() {
            [Value::Array(rows)] => rows,
            _ => {
                return Err(CliError::bad_parameter(
                    "--items",
                    format!("{} must identify one result array", py_repr_str(items)),
                ));
            }
        }
    } else if let Value::Array(rows) = data {
        rows
    } else {
        single = [data.clone()];
        &single
    };
    let mut result = select_rows(rows, o)?;
    if let Some(items) = items {
        result["meta"]["items"] = json!(items);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Value> {
        vec![
            json!({"id": 1, "name": "Alpha", "tags": [{"k": "a"}, {"k": "b"}]}),
            json!({"id": 2, "name": "beta", "tags": []}),
            json!({"id": 3, "name": "Gamma", "tags": [{"k": "a"}]}),
        ]
    }

    #[test]
    fn where_limit_offset_and_meta() {
        let o = ReportOptions { where_: vec!["id>=2".into()], limit: Some(1), ..Default::default() };
        let r = select_rows(&rows(), &o).unwrap();
        assert_eq!(r["data"], json!([rows()[1].clone()]));
        assert_eq!(
            pyjson::dumps(&r["meta"], &pyjson::COMPACT),
            r#"{"total":3,"matched":2,"returned":1,"offset":0,"limit":1,"truncated":true,"next_offset":1}"#
        );
    }

    #[test]
    fn glob_is_case_insensitive_and_projection_collects() {
        let o = ReportOptions {
            where_: vec!["name~*A".into()],
            fields: Some("id, tags[].k".into()),
            ..Default::default()
        };
        let r = select_rows(&rows(), &o).unwrap();
        assert_eq!(
            pyjson::dumps(&r["data"], &pyjson::COMPACT),
            r#"[{"id":1,"tags[].k":["a","b"]},{"id":2,"tags[].k":null},{"id":3,"tags[].k":"a"}]"#
        );
    }

    #[test]
    fn group_by_counts_sorted_by_key_text() {
        let o = ReportOptions { group_by: Some("tags[].k".into()), ..Default::default() };
        let r = select_rows(&rows(), &o).unwrap();
        assert_eq!(
            pyjson::dumps(&r["data"], &pyjson::COMPACT),
            r#"[{"value":"a","count":2},{"value":"b","count":1},{"value":null,"count":1}]"#
        );
    }

    #[test]
    fn predicate_parsing_and_glob() {
        assert!(parse_predicate("nothing").is_err());
        assert!(fnmatch("abc", "a[b-c]?") && !fnmatch("abc", "a[!b]c"));
    }
}
