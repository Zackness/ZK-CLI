//! Mapa del proyecto para que un agente no tenga que leerlo entero.
//!
//! Los fragmentos y sus vectores viven en la misma SQLite del IDE, separados por
//! proyecto. No hay modelo ni red: cada fragmento se convierte en un vector disperso
//! (hash de tokens) y la búsqueda es el producto escalar. Con eso basta para
//! devolver los trozos relevantes en vez de abrir el repositorio.
//!
//! Además se escribe `.zk/INDEX.md` y `.zk/search.tsv`. La búsqueda por línea
//! de comandos lee ese archivo del proyecto: no abre la SQLite central, así
//! que funciona aunque el agente no pueda escribir en el directorio de datos.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use rusqlite::{params, Connection, OpenFlags};

use crate::persist::{configure, Store};

const DIM: usize = 256;
const CHUNK_LINES: usize = 40;
const CHUNK_STEP: usize = 35;
const MAX_CHUNKS: usize = 2500;
const MAX_FILES: usize = 4000;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".zk",
    "vendor",
    "__pycache__",
    ".next",
    "coverage",
    "venv",
    ".venv",
    ".idea",
    ".vscode",
];

const EXTS: &[&str] = &[
    "rs", "toml", "md", "py", "js", "jsx", "ts", "tsx", "go", "java", "kt", "c", "h", "cpp", "hpp",
    "css", "scss", "html", "vue", "svelte", "astro", "sh", "sql", "rb", "php", "swift", "cs",
    "json", "yml", "yaml", "xml",
];

pub struct Hit {
    pub path: String,
    pub start: i64,
    pub end: i64,
    pub text: String,
    pub score: f32,
}

/// Indexa `root` (incremental por fecha de modificación) y reescribe `.zk/INDEX.md`.
pub fn refresh(store: &Store, root: &Path) -> Result<usize, String> {
    ensure_pointers(root);
    let conn = Connection::open(store.db_path()).map_err(|e| e.to_string())?;
    configure(&conn).map_err(|e| e.to_string())?;
    let ws = store.ws();
    let n = index_conn(&conn, ws, root)?;
    write_index_md(root, &conn, ws)?;
    write_search_tsv(root, &conn, ws)?;
    Ok(n)
}

/// Búsqueda sobre la base central (hoy solo la usan los tests; la CLI lee `.zk/search.tsv`).
#[cfg(test)]
pub fn search(db: &Path, ws: i64, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
    let conn = Connection::open(db).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    rank(&conn, ws, query, limit)
}

pub fn print_search(root: &Path, query: &str) -> Result<(), String> {
    let hits = match search_local(root, query, 6) {
        Ok(h) => h,
        Err(_) => search_sqlite_ro(root, query, 6).map_err(|e| {
            format!(
                "no está .zk/search.tsv y la base central no se pudo leer ({e}). \
                 Ejecuta zk-terminal --index desde una terminal con permiso de escritura."
            )
        })?,
    };
    if hits.is_empty() {
        println!("(sin resultados — si el proyecto no está indexado: zk-terminal --index)");
        return Ok(());
    }
    for h in &hits {
        let body: String = h.text.chars().take(700).collect();
        println!(
            "--- {}:{}-{}  ({:.0}%)",
            h.path,
            h.start,
            h.end,
            h.score * 100.0
        );
        println!("{body}");
        println!();
    }
    Ok(())
}

/// Búsqueda sobre `.zk/search.tsv`. No abre SQLite.
pub fn search_local(root: &Path, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
    let path = root.join(".zk").join("search.tsv");
    let data = fs::read_to_string(&path).map_err(|_| "falta .zk/search.tsv".to_string())?;
    let q = embed(query);
    if q.iter().all(|x| *x == 0.0) {
        return Ok(Vec::new());
    }
    let mut hits = Vec::new();
    for line in data.lines() {
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(4, '\t');
        let Some(path) = parts.next() else { continue };
        let Some(start) = parts.next().and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        let Some(end) = parts.next().and_then(|s| s.parse::<i64>().ok()) else {
            continue;
        };
        let Some(raw) = parts.next() else { continue };
        let text = unescape_text(raw);
        let vec = embed(&text);
        let score = dot(&q, &vec);
        if score <= 0.0 {
            continue;
        }
        hits.push(Hit {
            path: path.to_string(),
            start,
            end,
            text,
            score,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(limit);
    Ok(hits)
}

fn search_sqlite_ro(root: &Path, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
    let db = crate::persist::default_db_path();
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let _ = conn.pragma_update(None, "query_only", "ON");
    let root_s = root.to_string_lossy().to_string();
    let ws: i64 = conn
        .query_row(
            "SELECT id FROM workspaces WHERE root = ?1",
            params![root_s],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    rank(&conn, ws, query, limit)
}

fn rank(conn: &Connection, ws: i64, query: &str, limit: usize) -> Result<Vec<Hit>, String> {
    let q = embed(query);
    if q.iter().all(|x| *x == 0.0) {
        return Ok(Vec::new());
    }
    let mut st = conn
        .prepare("SELECT path, start_line, end_line, text, vec FROM kb_chunks WHERE ws = ?1")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![ws], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Vec<u8>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut hits = Vec::new();
    for row in rows {
        let (path, start, end, text, blob) = row.map_err(|e| e.to_string())?;
        let Some(vec) = decode(&blob) else { continue };
        let score = dot(&q, &vec);
        if score <= 0.0 {
            continue;
        }
        hits.push(Hit {
            path,
            start,
            end,
            text,
            score,
        });
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    hits.truncate(limit);
    Ok(hits)
}

fn index_conn(conn: &Connection, ws: i64, root: &Path) -> Result<usize, String> {
    let mut known: HashMap<String, i64> = HashMap::new();
    {
        let mut st = conn
            .prepare("SELECT path, mtime FROM kb_files WHERE ws = ?1")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(params![ws], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (p, m) = row.map_err(|e| e.to_string())?;
            known.insert(p, m);
        }
    }

    let files = collect_files(root);
    let seen: HashSet<String> = files.iter().map(|(p, _)| p.clone()).collect();

    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    for (path, _) in &known {
        if !seen.contains(path) {
            tx.execute(
                "DELETE FROM kb_chunks WHERE ws = ?1 AND path = ?2",
                params![ws, path],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM kb_files WHERE ws = ?1 AND path = ?2",
                params![ws, path],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    let mut total = count_chunks(&tx, ws)?;
    for (rel, mtime) in &files {
        if known.get(rel) == Some(mtime) {
            continue;
        }
        tx.execute(
            "DELETE FROM kb_chunks WHERE ws = ?1 AND path = ?2",
            params![ws, rel],
        )
        .map_err(|e| e.to_string())?;
        let abs = root.join(rel);
        let text = fs::read_to_string(&abs).unwrap_or_default();
        if text.contains('\0') {
            continue;
        }
        for (start, end, body) in chunk(&text) {
            if total >= MAX_CHUNKS {
                break;
            }
            let vec = encode(&embed(&format!("{rel}\n{body}")));
            tx.execute(
                "INSERT INTO kb_chunks(ws, path, start_line, end_line, text, vec) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![ws, rel, start as i64, end as i64, body, vec],
            )
            .map_err(|e| e.to_string())?;
            total += 1;
        }
        tx.execute(
            "INSERT INTO kb_files(ws, path, mtime) VALUES(?1, ?2, ?3)
             ON CONFLICT(ws, path) DO UPDATE SET mtime = excluded.mtime",
            params![ws, rel, mtime],
        )
        .map_err(|e| e.to_string())?;
        if total >= MAX_CHUNKS {
            break;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    count_chunks(conn, ws)
}

fn count_chunks(conn: &Connection, ws: i64) -> Result<usize, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM kb_chunks WHERE ws = ?1",
        params![ws],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n as usize)
    .map_err(|e| e.to_string())
}

fn collect_files(root: &Path) -> Vec<(String, i64)> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.truncate(MAX_FILES);
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, i64)>) {
    if depth > 12 || out.len() >= MAX_FILES {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut dirs = Vec::new();
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') && name != ".github" {
            continue;
        }
        let path = ent.path();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                dirs.push(path);
            }
            continue;
        }
        if !wanted_file(&name) {
            continue;
        }
        let Ok(meta) = ent.metadata() else { continue };
        if meta.len() > 200_000 {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        out.push((rel, mtime));
        if out.len() >= MAX_FILES {
            return;
        }
    }
    dirs.sort();
    for d in dirs {
        walk(root, &d, depth + 1, out);
    }
}

fn wanted_file(name: &str) -> bool {
    matches!(name, "Dockerfile" | "Makefile" | "README" | "Gemfile")
        || Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn chunk(text: &str) -> Vec<(usize, usize, String)> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() && out.len() < 30 {
        let end = (i + CHUNK_LINES).min(lines.len());
        let body = lines[i..end].join("\n");
        if body.chars().any(|c| c.is_ascii_alphanumeric()) {
            out.push((i + 1, end, body));
        }
        if end == lines.len() {
            break;
        }
        i += CHUNK_STEP;
    }
    out
}

fn embed(text: &str) -> [f32; DIM] {
    let mut v = [0f32; DIM];
    for tok in tokens(text) {
        let h = fnv(&tok);
        let i = (h as usize) % DIM;
        let sign = if (h >> 8) & 1 == 0 { 1.0 } else { -1.0 };
        v[i] += sign;
    }
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        for x in &mut v {
            *x /= norm;
        }
    }
    v
}

fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if !cur.is_empty() {
            split_token(&mut out, &cur);
            cur.clear();
        }
    }
    if !cur.is_empty() {
        split_token(&mut out, &cur);
    }
    out
}

fn split_token(out: &mut Vec<String>, raw: &str) {
    for part in raw.split('_') {
        let mut buf = String::new();
        let chars: Vec<char> = part.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            if c.is_uppercase() && !buf.is_empty() {
                let prev_lower = buf.chars().last().is_some_and(|p| p.is_lowercase());
                let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
                if prev_lower || next_lower {
                    emit(out, &buf);
                    buf.clear();
                }
            }
            buf.push(*c);
        }
        emit(out, &buf);
    }
}

fn emit(out: &mut Vec<String>, raw: &str) {
    let t = raw.to_lowercase();
    if t.len() >= 3 && t.chars().any(|c| c.is_ascii_alphabetic()) {
        out.push(t);
    }
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn encode(v: &[f32; DIM]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DIM * 4);
    for x in v {
        out.extend_from_slice(&x.to_le_bytes());
    }
    out
}

fn decode(blob: &[u8]) -> Option<[f32; DIM]> {
    if blob.len() != DIM * 4 {
        return None;
    }
    let mut v = [0f32; DIM];
    for (i, slot) in v.iter_mut().enumerate() {
        let b: [u8; 4] = blob[i * 4..i * 4 + 4].try_into().ok()?;
        *slot = f32::from_le_bytes(b);
    }
    Some(v)
}

fn dot(a: &[f32; DIM], b: &[f32; DIM]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn ensure_pointers(root: &Path) {
    let body = "\
# zk-terminal

Antes de explorar el repositorio, lee `.zk/INDEX.md`.
Para buscar un tema y recibir solo los fragmentos, sin abrir archivos enteros:

```
zk-terminal --search \"lo que necesitas\"
```

El índice es local (`.zk/search.tsv`, por proyecto) y existe para gastar menos contexto.
`zk-terminal --search` lee ese archivo y no necesita escribir en la base central.
";
    for name in ["CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
        let path = root.join(name);
        if !path.exists() {
            let _ = fs::write(path, body);
        }
    }
}

fn write_index_md(root: &Path, conn: &Connection, ws: i64) -> Result<(), String> {
    let dir = root.join(".zk");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut files: Vec<String> = Vec::new();
    {
        let mut st = conn
            .prepare("SELECT DISTINCT path FROM kb_chunks WHERE ws = ?1 ORDER BY path LIMIT 180")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(params![ws], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            files.push(row.map_err(|e| e.to_string())?);
        }
    }
    let mut md = String::from(
        "# Mapa del proyecto\n\n\
         Léelo antes de recorrer el repositorio. No sustituye al código: señala dónde mirar.\n\
         Para un tema concreto, sin abrir archivos grandes:\n\n\
         ```\nzk-terminal --search \"consulta\"\n```\n\n\
         `zk-terminal --search` lee `.zk/search.tsv` en este proyecto y no abre la base central.\n\n\
         ## Archivos\n\n",
    );
    if files.is_empty() {
        md.push_str("(aún no hay archivos de código indexados)\n");
    } else {
        for f in &files {
            md.push_str("- ");
            md.push_str(f);
            md.push('\n');
        }
    }
    fs::write(dir.join("INDEX.md"), md).map_err(|e| e.to_string())
}

fn write_search_tsv(root: &Path, conn: &Connection, ws: i64) -> Result<(), String> {
    let path = root.join(".zk").join("search.tsv");
    let mut st = conn
        .prepare("SELECT path, start_line, end_line, text FROM kb_chunks WHERE ws = ?1")
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![ws], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let mut out = String::new();
    for row in rows {
        let (file, start, end, text) = row.map_err(|e| e.to_string())?;
        out.push_str(&field(&file));
        out.push('\t');
        out.push_str(&start.to_string());
        out.push('\t');
        out.push_str(&end.to_string());
        out.push('\t');
        out.push_str(&escape_text(&text));
        out.push('\n');
    }
    fs::write(path, out).map_err(|e| e.to_string())
}

fn field(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn escape_text(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', " ")
        .replace('\r', "")
        .replace('\n', "\\n")
}

fn unescape_text(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::new_session_id;

    #[test]
    fn search_finds_the_file_that_mentions_the_token() {
        let dir =
            std::env::temp_dir().join(format!("zk-kb-{}-{}", std::process::id(), new_session_id()));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("src/alpha.rs"),
            "pub fn zxqtokenalpha() { /* handler */ }\n",
        )
        .unwrap();
        fs::write(
            dir.join("src/beta.rs"),
            "pub fn widget() { let color = 1; }\n",
        )
        .unwrap();
        let db = dir.join("zk.db");
        let store = Store::open_at(&db, &dir).unwrap();
        let n = refresh(&store, &dir).unwrap();
        assert!(n >= 2, "fragmentos: {n}");
        let hits = search(&db, store.ws(), "zxqtokenalpha", 3).unwrap();
        assert!(!hits.is_empty(), "sin resultados");
        assert!(
            hits[0].path.ends_with("alpha.rs"),
            "eligió {:?}, no alpha",
            hits[0].path
        );
        assert!(dir.join(".zk/INDEX.md").is_file());
        assert!(dir.join("CLAUDE.md").is_file());
        let local = search_local(&dir, "zxqtokenalpha", 3).unwrap();
        assert!(
            local[0].path.ends_with("alpha.rs"),
            "el índice local eligió {:?}",
            local[0].path
        );
        // La segunda pasada no duplica.
        let again = refresh(&store, &dir).unwrap();
        assert_eq!(again, n);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn camel_and_snake_case_share_tokens() {
        let a = tokens("loadComposer");
        let b = tokens("load_composer");
        assert!(
            a.contains(&"load".into()) && a.contains(&"composer".into()),
            "{a:?}"
        );
        assert!(
            b.contains(&"load".into()) && b.contains(&"composer".into()),
            "{b:?}"
        );
    }
}
