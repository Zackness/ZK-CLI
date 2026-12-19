use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "nemotron".into(),
            api_key_env: String::new(),
        }
    }
}

impl Config {
    pub fn path(root: &Path) -> PathBuf {
        root.join(".zk").join("local-model.json")
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let path = Self::path(root);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(format!("No se pudo leer {}: {error}", path.display())),
        };
        let config: Self = serde_json::from_str(&contents)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if config.model.trim().is_empty() {
            return Err(format!("{}: falta el campo model", path.display()));
        }
        Ok(config)
    }

    pub fn write_default(root: &Path) -> Result<PathBuf, String> {
        let path = Self::path(root);
        if !path.exists() {
            std::fs::create_dir_all(path.parent().unwrap_or(root))
                .map_err(|error| format!("No se pudo crear .zk: {error}"))?;
            let contents = serde_json::to_string_pretty(&Self::default())
                .map_err(|error| error.to_string())?;
            std::fs::write(&path, format!("{contents}\n"))
                .map_err(|error| format!("No se pudo crear {}: {error}", path.display()))?;
        }
        Ok(path)
    }

    pub fn complete(&self, model: &str, prompt: &str) -> Result<String, String> {
        if model.trim().is_empty() {
            return Err("El modelo local no tiene nombre; revisa .zk/local-model.json".into());
        }
        let endpoint = Endpoint::parse(&self.base_url)?;
        let body = json!({
            "model": model,
            "messages": [
                {
                    "role": "system",
                    "content": "Eres un asistente de programación que responde en el idioma del usuario. Puedes explicar el repositorio y proponer código, pero esta conexión no dispone de herramientas para ejecutar comandos ni modificar archivos. No afirmes que hiciste cambios o ejecutaste pruebas."
                },
                {"role": "user", "content": prompt}
            ],
            "stream": false
        });
        let body = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
        let key = if self.api_key_env.trim().is_empty() {
            None
        } else {
            Some(std::env::var(&self.api_key_env).map_err(|_| {
                format!(
                    "Falta la variable de entorno {} para el modelo local",
                    self.api_key_env
                )
            })?)
        };
        let response = endpoint.post(&body, key.as_deref())?;
        let value: Value = serde_json::from_slice(&response)
            .map_err(|error| format!("Respuesta JSON inválida del modelo local: {error}"))?;
        if let Some(message) = value.pointer("/error/message").and_then(Value::as_str) {
            return Err(format!("El modelo local respondió: {message}"));
        }
        let content = value
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| {
                "El modelo local no devolvió texto en choices[0].message.content".to_string()
            })?;
        Ok(content.to_owned())
    }
}

struct Endpoint {
    address: std::net::SocketAddr,
    authority: String,
    path: String,
}

impl Endpoint {
    fn parse(base_url: &str) -> Result<Self, String> {
        let rest = base_url
            .strip_prefix("http://")
            .ok_or_else(|| "El modelo local debe usar una URL http:// de loopback".to_string())?;
        let (authority, path) = rest
            .split_once('/')
            .map_or((rest, ""), |(authority, path)| (authority, path));
        if authority.is_empty()
            || authority.contains('@')
            || authority.contains(['?', '#', '\\', '\r', '\n', ' '])
            || path.contains(['?', '#', '\\', '\r', '\n', ' '])
        {
            return Err("URL del modelo local inválida".into());
        }
        let (host, port) = parse_authority(authority)?;
        let addresses: Vec<_> = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|error| format!("No se pudo resolver el servidor local: {error}"))?
            .collect();
        let address = addresses
            .into_iter()
            .find(|address| address.ip().is_loopback())
            .ok_or_else(|| {
                "Por privacidad, el modelo local solo admite una dirección loopback".to_string()
            })?;
        let path = if path.is_empty() {
            "/chat/completions".to_string()
        } else {
            format!("/{}/chat/completions", path.trim_end_matches('/'))
        };
        Ok(Self {
            address,
            authority: authority.to_owned(),
            path,
        })
    }

    fn post(&self, body: &[u8], api_key: Option<&str>) -> Result<Vec<u8>, String> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(5))
            .map_err(|error| {
                format!(
                    "No se pudo conectar al modelo local ({}): {error}",
                    self.authority
                )
            })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(300)))
            .map_err(|error| error.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(30)))
            .map_err(|error| error.to_string())?;
        let mut request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: {}\r\n",
            self.path,
            self.authority,
            body.len()
        );
        if let Some(key) = api_key {
            if key.contains(['\r', '\n']) {
                return Err("La clave API contiene caracteres inválidos".into());
            }
            request.push_str(&format!("Authorization: Bearer {key}\r\n"));
        }
        request.push_str("\r\n");
        stream
            .write_all(request.as_bytes())
            .and_then(|_| stream.write_all(body))
            .map_err(|error| format!("No se pudo enviar la solicitud al modelo local: {error}"))?;

        const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
        let mut response = Vec::new();
        stream
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut response)
            .map_err(|error| format!("No se pudo leer la respuesta del modelo local: {error}"))?;
        if response.len() as u64 > MAX_RESPONSE {
            return Err("La respuesta del modelo local supera el límite de 16 MiB".into());
        }
        parse_response(&response)
    }
}

fn parse_authority(authority: &str) -> Result<(String, u16), String> {
    if let Some(ipv6) = authority.strip_prefix('[') {
        let (host, port) = ipv6
            .split_once(']')
            .ok_or_else(|| "URL IPv6 inválida".to_string())?;
        let port = if port.is_empty() {
            80
        } else {
            port.strip_prefix(':')
                .ok_or_else(|| "Puerto inválido en la URL local".to_string())?
                .parse()
                .map_err(|_| "Puerto inválido en la URL local".to_string())?
        };
        return Ok((host.to_owned(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => (
            host,
            port.parse()
                .map_err(|_| "Puerto inválido en la URL local".to_string())?,
        ),
        Some(_) if authority.contains(':') => return Err("Puerto inválido en la URL local".into()),
        _ => (authority, 80),
    };
    if host.is_empty() || port == 0 {
        return Err("Host o puerto inválido en la URL local".into());
    }
    Ok((host.to_owned(), port))
}

fn parse_response(response: &[u8]) -> Result<Vec<u8>, String> {
    let boundary = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| "El servidor local envió una respuesta HTTP inválida".to_string())?;
    let headers = std::str::from_utf8(&response[..boundary])
        .map_err(|_| "Cabeceras HTTP inválidas del servidor local".to_string())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| "El servidor local no indicó un estado HTTP".to_string())?;
    let mut body = response[boundary + 4..].to_vec();
    if headers.lines().any(|line| {
        line.to_ascii_lowercase().starts_with("transfer-encoding:")
            && line.to_ascii_lowercase().contains("chunked")
    }) {
        body = decode_chunked(&body)?;
    }
    if !(200..300).contains(&status) {
        let detail = String::from_utf8_lossy(&body);
        let detail: String = detail.chars().take(500).collect();
        return Err(format!(
            "El servidor local respondió HTTP {status}: {detail}"
        ));
    }
    Ok(body)
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| "Respuesta chunked inválida del modelo local".to_string())?;
        let size = std::str::from_utf8(&body[..line_end])
            .ok()
            .and_then(|line| line.split(';').next())
            .and_then(|size| usize::from_str_radix(size.trim(), 16).ok())
            .ok_or_else(|| "Tamaño de fragmento HTTP inválido".to_string())?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(decoded);
        }
        if body.len() < size + 2 || &body[size..size + 2] != b"\r\n" {
            return Err("Fragmento HTTP truncado del modelo local".into());
        }
        decoded.extend_from_slice(&body[..size]);
        body = &body[size + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn config_defaults_to_a_local_nemotron_endpoint() {
        let config = Config::default();
        assert_eq!(config.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(config.model, "nemotron");
        assert!(config.api_key_env.is_empty());
    }

    #[test]
    fn completes_openai_compatible_local_chat() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            let body_start = loop {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(boundary) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break boundary + 4;
                }
            };
            let headers = String::from_utf8_lossy(&request[..body_start]);
            assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1"));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap();
            while request.len() < body_start + length {
                let count = socket.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let body: Value =
                serde_json::from_slice(&request[body_start..body_start + length]).unwrap();
            assert_eq!(body["model"], "nemotron");
            assert_eq!(body["messages"][1]["content"], "hola");
            let response =
                json!({"choices":[{"message":{"content":"Respuesta local"}}]}).to_string();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });
        let config = Config {
            base_url: format!("http://{address}/v1"),
            ..Config::default()
        };
        assert_eq!(
            config.complete("nemotron", "hola").unwrap(),
            "Respuesta local"
        );
        server.join().unwrap();
    }

    #[test]
    fn local_model_rejects_non_loopback_endpoints() {
        let config = Config {
            base_url: "http://192.0.2.1:11434/v1".into(),
            ..Config::default()
        };
        assert!(config
            .complete("nemotron", "hola")
            .unwrap_err()
            .contains("loopback"));
    }
}
