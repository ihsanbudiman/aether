//! A local, bounded grammar for request variables and response assertions.
//! There is no JS engine, extension loading, I/O, looping or user-defined code.
use serde_json::Value;
use std::collections::BTreeMap;

type Vars = BTreeMap<String, String>;
type Check<T> = Result<T, &'static str>;
const SYNTAX: &str = "Unsupported syntax in local script.";
const MAX_BODY: usize = 1024 * 1024;

#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Collection {
    pub pre: String,
    pub post: String,
}
impl Collection {
    pub fn is_empty(&self) -> bool {
        self.pre.is_empty() && self.post.is_empty()
    }
    pub fn before(&self, request: &str, vars: &mut Vars) -> Result<(), String> {
        before(&self.pre, vars).map_err(|e| format!("Collection pre-request: {e}"))?;
        before(request, vars)
    }
    pub fn after(
        &self,
        request: &str,
        status: u16,
        elapsed: u64,
        body: Option<&str>,
        vars: &mut Vars,
    ) -> Result<Vec<String>, String> {
        let mut results = after_preview(request, status, elapsed, body, vars)?;
        results.extend(
            after_preview(&self.post, status, elapsed, body, vars)
                .map_err(|e| format!("Collection post-response: {e}"))?,
        );
        Ok(results)
    }
}
impl crate::Workspace {
    pub fn scripts(&self, folder: &str) -> Collection {
        self.folder_details
            .get(folder.split('/').next().unwrap_or_default())
            .map(|d| d.scripts.clone())
            .unwrap_or_default()
    }
}

pub fn before(script: &str, vars: &mut Vars) -> Result<(), String> {
    run(script, None, vars).map(drop)
}
pub fn after(
    script: &str,
    status: u16,
    elapsed_ms: u64,
    body: &str,
    vars: &mut Vars,
) -> Result<Vec<String>, String> {
    after_preview(script, status, elapsed_ms, Some(body), vars)
}

/// Pass None for unavailable, binary or truncated bodies. Status and timing
/// assertions remain valid without mistaking an unavailable body for empty text.
pub fn after_preview(
    script: &str,
    status: u16,
    elapsed_ms: u64,
    body: Option<&str>,
    vars: &mut Vars,
) -> Result<Vec<String>, String> {
    run(
        script,
        Some(Response {
            status,
            elapsed_ms,
            body,
            json: None,
        }),
        vars,
    )
}

struct Response<'a> {
    status: u16,
    elapsed_ms: u64,
    body: Option<&'a str>,
    json: Option<Value>,
}
struct Local<'a> {
    rest: &'a str,
    response: Option<Response<'a>>,
    vars: &'a Vars,
    writes: Vars,
    passed: Vec<String>,
    remaining: usize,
}

fn run(
    script: &str,
    response: Option<Response<'_>>,
    vars: &mut Vars,
) -> Result<Vec<String>, String> {
    if script.len() > 16 * 1024 {
        return Err("Local scripts are limited to 16 KiB.".into());
    }
    let mut local = Local {
        rest: script,
        response,
        vars,
        writes: Vars::new(),
        passed: Vec::new(),
        remaining: 64,
    };
    local.space();
    while !local.rest.is_empty() {
        let line = 1 + script[..script.len() - local.rest.len()]
            .matches('\n')
            .count();
        local
            .statement()
            .map_err(|message| format!("Line {line}. {message}"))?;
        local.eat(";");
        local.space();
    }
    let Local { passed, writes, .. } = local;
    vars.extend(writes);
    Ok(passed)
}

impl Local<'_> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start();
        while self.rest.starts_with("//") {
            self.rest = self
                .rest
                .split_once('\n')
                .map_or("", |(_, tail)| tail.trim_start());
        }
    }
    fn eat(&mut self, token: &str) -> bool {
        self.space();
        if let Some(tail) = self.rest.strip_prefix(token) {
            self.rest = tail;
            true
        } else {
            false
        }
    }
    fn need(&mut self, token: &str) -> Check<()> {
        self.eat(token).then_some(()).ok_or(SYNTAX)
    }
    fn charge(&mut self) -> Check<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("Local scripts are limited to 64 operations.")?;
        Ok(())
    }
    fn string(&mut self) -> Check<String> {
        self.space();
        let mut chars = self.rest.chars();
        let quote = chars
            .next()
            .filter(|q| matches!(q, '\'' | '"'))
            .ok_or(SYNTAX)?;
        let mut out = String::new();
        while let Some(c) = chars.next() {
            if c == quote {
                self.rest = chars.as_str();
                return Ok(out);
            }
            out.push(match c {
                '\\' => match chars.next() {
                    Some(c @ ('\\' | '\'' | '"' | '/')) => c,
                    Some('r') => '\r',
                    Some('n') => '\n',
                    Some('t') => '\t',
                    _ => return Err("Unsupported string escape."),
                },
                '\n' | '\r' => return Err(SYNTAX),
                _ => c,
            });
        }
        Err("Unclosed string.")
    }

    fn statement(&mut self) -> Check<()> {
        self.charge()?;
        if self.eat("pm.variables.set") {
            self.need("(")?;
            let key = self.string()?;
            if key.is_empty()
                || key.len() > 128
                || key.trim() != key
                || key.contains(['{', '}'])
                || key.contains(char::is_control)
            {
                return Err("Invalid variable name.");
            }
            self.need(",")?;
            let value = match self.value()? {
                Value::String(s) => s,
                v => v.to_string(),
            };
            if value.len() > 4096 {
                return Err("A local variable cannot exceed 4 KiB.");
            }
            self.need(")")?;
            self.writes.insert(key, value);
            return Ok(());
        }
        if self.response.is_none() {
            return Err("Pre-request scripts support pm.variables.set only.");
        }
        self.need("pm.test")?;
        self.need("(")?;
        let label = self.string()?;
        if label.trim().is_empty() || label.len() > 120 || label.contains(char::is_control) {
            return Err("Provide a short, single-line test name.");
        }
        self.need(",")?;
        let function = self.eat("function");
        self.need("(")?;
        self.need(")")?;
        if !function {
            self.need("=>")?;
        }
        if self.eat("{") {
            loop {
                self.assertion()?;
                self.eat(";");
                if self.eat("}") {
                    break;
                }
            }
        } else if !function {
            self.assertion()?;
        } else {
            return Err(SYNTAX);
        }
        self.need(")")?;
        self.passed.push(label);
        Ok(())
    }

    fn assertion(&mut self) -> Check<()> {
        self.charge()?;
        let pass = if self.eat("pm.response.to.have.status") {
            self.need("(")?;
            let expected = self.value()?;
            self.need(")")?;
            expected.as_u64() == self.response.as_ref().map(|r| r.status as u64)
        } else {
            self.need("pm.expect")?;
            self.need("(")?;
            let actual = self.value()?;
            self.need(")")?;
            self.need(".to.")?;
            let op = if self.eat("eql") || self.eat("equal") {
                "equal"
            } else if self.eat("include") {
                "include"
            } else if self.eat("be.below") {
                "below"
            } else if self.eat("be.above") {
                "above"
            } else {
                return Err(
                    "Unsupported assertion. Use equal, eql, include, be.below or be.above.",
                );
            };
            self.need("(")?;
            let expected = self.value()?;
            self.need(")")?;
            match op {
                "equal" => actual == expected,
                "include" => actual
                    .as_str()
                    .zip(expected.as_str())
                    .is_some_and(|(a, b)| a.contains(b)),
                _ => actual
                    .as_f64()
                    .zip(expected.as_f64())
                    .is_some_and(|(a, b)| if op == "below" { a < b } else { a > b }),
            }
        };
        pass.then_some(()).ok_or("Assertion failed.")
    }

    fn value(&mut self) -> Check<Value> {
        self.space();
        if self.rest.starts_with(['\'', '"']) {
            return self.string().map(Value::String);
        }
        if self.eat("pm.variables.get") {
            self.need("(")?;
            let name = self.string()?;
            self.need(")")?;
            let v = self
                .writes
                .get(&name)
                .or_else(|| self.vars.get(&name))
                .ok_or("Variable is missing.")?;
            if v.len() > 4096 {
                return Err("A local variable cannot exceed 4 KiB.");
            }
            return Ok(Value::String(v.clone()));
        }
        if self.eat("pm.response.") {
            if self.response.is_none() {
                return Err("The response is available only after sending.");
            }
            if self.eat("code") {
                return Ok(self.response.as_ref().unwrap().status.into());
            }
            if self.eat("responseTime") {
                return Ok(self.response.as_ref().unwrap().elapsed_ms.into());
            }
            let text = self.eat("text()");
            if !text {
                self.need("json()")?;
            }
            let response = self.response.as_mut().unwrap();
            let body = response
                .body
                .ok_or("Body assertions need a complete text response.")?;
            if body.len() > MAX_BODY {
                return Err("Response access in scripts is limited to 1 MiB.");
            }
            if text {
                return Ok(Value::String(body.to_string()));
            }
            if response.json.is_none() {
                response.json =
                    Some(serde_json::from_str(body).map_err(|_| "Expected a JSON response.")?);
            }
            let mut value = response.json.as_ref().unwrap();
            let mut depth = 0;
            while self.rest.starts_with(['.', '[']) {
                depth += 1;
                if depth > 16 {
                    return Err("JSON paths are limited to 16 segments.");
                }
                let (next, tail) = if let Some(path) = self.rest.strip_prefix('.') {
                    let end = path
                        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .unwrap_or(path.len());
                    if end == 0 {
                        return Err(SYNTAX);
                    }
                    (value.get(&path[..end]), &path[end..])
                } else {
                    let (index, tail) = self.rest[1..].split_once(']').ok_or(SYNTAX)?;
                    (value.get(index.parse::<usize>().map_err(|_| SYNTAX)?), tail)
                };
                self.rest = tail;
                value = next.ok_or("JSON path was not found.")?;
            }
            if value.is_object() || value.is_array() {
                return Err("Select a scalar JSON field.");
            }
            return Ok(value.clone());
        }
        let end = self
            .rest
            .find(|c: char| c.is_whitespace() || c == ')' || c == ',')
            .unwrap_or(self.rest.len());
        let (literal, tail) = self.rest.split_at(end);
        if !literal.starts_with(|c: char| c.is_ascii_digit() || c == '-')
            && !matches!(literal, "true" | "false" | "null")
        {
            return Err(SYNTAX);
        }
        self.rest = tail;
        serde_json::from_str(literal).map_err(|_| SYNTAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_and_nested_response_values_are_scoped_to_the_map() {
        let mut vars = Vars::new();
        before(
            r#"// defaults
            pm.variables.set('page', 2);
            pm.variables.set("copy",pm.variables.get("page"))"#,
            &mut vars,
        )
        .unwrap();
        assert_eq!(vars["copy"], "2");
        let tests = after(
            r#"
            pm.variables.set("owner",pm.response.json().users[0].id);
            pm.test("ok", function () {
                pm.response.to.have.status(201);
                pm.expect(pm.response.code).to.eql(201);
                pm.expect(pm.response.json().created).to.equal(true);
            });
            pm.test('quick', () => pm.expect(pm.response.responseTime).to.be.below(300));
            pm.test("matches", ()=>{pm.expect(pm.response.text()).to.include("users");});
        "#,
            201,
            32,
            r#"{"created":true,"users":[{"id":7}]}"#,
            &mut vars,
        )
        .unwrap();
        assert_eq!(tests, ["ok", "quick", "matches"]);
        assert_eq!(vars["owner"], "7");
    }

    #[test]
    fn invalid_and_failing_scripts_are_atomic_and_do_not_echo_values() {
        let mut vars = Vars::from([("x".to_string(), "private".to_string())]);
        for script in [
            r#"pm.test("secret",()=>pm.expect(pm.variables.get("x")).to.equal("expected"))"#,
            r#"pm.test("secret",()=>pm.expect(pm.response.json().absent).to.equal("expected"))"#,
            "pm.sendRequest('secret')",
            "while(true){}",
            "fetch('secret')",
            r#"pm.test("secret",()=>{})"#,
            r#"pm.variables.set("bad", require("secret"))"#,
        ] {
            let source = format!("pm.variables.set('rollback', 'private');\n{script}");
            let err = after(&source, 200, 2, "{}", &mut vars).unwrap_err();
            assert!(err.contains("Line 2"));
            assert!(
                !err.contains("private") && !err.contains("secret") && !err.contains("expected")
            );
            assert!(!vars.contains_key("rollback"));
        }
        assert!(before("pm.variables.set('code',pm.response.code)", &mut vars).is_err());
    }

    #[test]
    fn source_operation_and_response_limits_are_enforced() {
        let mut vars = Vars::new();
        assert!(before(&" ".repeat(16 * 1024 + 1), &mut vars).is_err());
        assert!(before(&"pm.variables.set('x', 1);".repeat(65), &mut vars).is_err());
        let large = "a".repeat(MAX_BODY + 1);
        assert!(
            after(
                "pm.variables.set('x',pm.response.text())",
                200,
                0,
                &large,
                &mut vars
            )
            .is_err()
        );
        assert!(
            after(
                "pm.test('ok',()=>pm.response.to.have.status(200))",
                200,
                0,
                &large,
                &mut vars
            )
            .is_ok()
        );
        assert!(vars.is_empty());
    }
}
