use crate::{Failure, Result, MAX_BODY};
use crate::ipc::MAX_SECRET;
use std::{collections::BTreeSet, fmt, net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr}, time::Duration};
use ureq::{Agent, Error};
use ureq::http::{header, HeaderMap, HeaderValue, Uri};
use ureq::unversioned::{resolver::{Resolver, ResolvedSocketAddrs}, transport::{DefaultConnector, NextTimeout}};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
enum Resource {
    Responses,
    Models,
}

impl Resource {
    fn path(self) -> &'static str {
        match self {
            Self::Responses => "/v1/responses",
            Self::Models => "/v1/models",
        }
    }
}

pub(crate) struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    pub(crate) fn new(bytes: Zeroizing<Vec<u8>>) -> Result<Self> {
        // RFC bearer token's visible token chars; no whitespace/control.
        if bytes.is_empty() || bytes.len() > MAX_SECRET {
            return Err(Failure::Credential);
        }
        let mut padding = false;
        let mut count = 0usize;
        for &b in bytes.iter() {
            if b == b'=' {
                padding = true;
            } else if !padding && (b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')) {
                count += 1;
            } else {
                return Err(Failure::Credential);
            }
        }
        if count == 0 {
            return Err(Failure::Credential);
        }
        Ok(Self(bytes))
    }

    pub(crate) fn contains(&self, bytes: &[u8]) -> bool {
        bytes.windows(self.0.len()).any(|part| part == self.0.as_slice())
    }

    fn auth(&self) -> Result<HeaderValue> {
        let mut bearer = Zeroizing::new(Vec::with_capacity(self.0.len() + 7));
        bearer.extend_from_slice(b"Bearer ");
        bearer.extend_from_slice(&self.0);
        let mut header = HeaderValue::from_bytes(&bearer).map_err(|_| Failure::Credential)?;
        header.set_sensitive(true);
        Ok(header)
    }
}

pub(crate) struct Route {
    origin: String,
    host: String,
    port: u16,
    addresses: Vec<SocketAddr>,
    https: bool,
}

fn public_v4(a: Ipv4Addr) -> bool {
    let [x,y,z,w] = a.octets();
    !(x == 0 || x == 10 || x == 127 || x >= 224
        || (x == 100 && (64..=127).contains(&y))
        || (x == 169 && y == 254)
        || (x == 172 && (16..=31).contains(&y))
        || (x == 192 && ((y == 0 && (z == 0 || z == 2)) || y == 168
            || (y == 88 && z == 99) || (y == 52 && z == 193)
            || (y == 31 && z == 196) || (y == 175 && z == 48)))
        || (x == 198 && (y == 18 || y == 19 || (y == 51 && z == 100)))
        || (x == 203 && y == 0 && z == 113)
        // Known cloud service/control-plane endpoint, publicly numbered.
        || [x,y,z,w] == [168,63,129,16])
}

fn public_v6(a: Ipv6Addr) -> bool {
    let [a,b,..] = a.segments();
    // Conservative global-unicast subset; no mapped IPv4, NAT64, local,
    // link-local, multicast, transition/benchmark/documentation prefixes.
    (0x2000..=0x3fff).contains(&a)
        && !(a == 0x2001 && (b <= 0x01ff || b == 0x0db8))
        && a != 0x2002
        && a != 0x3fff
}

fn public(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => public_v4(a),
        IpAddr::V6(a) => public_v6(a),
    }
}

fn canonical_host(host: &str) -> bool {
    if host.len() > 253 || !host.contains('.') || host.parse::<IpAddr>().is_ok()
        || host.split('.').next_back().is_none_or(|tld| !tld.as_bytes().first().is_some_and(u8::is_ascii_lowercase))
        || ["localhost", "local", "internal", "test", "invalid", "example", "onion", "arpa"]
            .iter().any(|suffix| host == *suffix || host.strip_suffix(*suffix).is_some_and(|p| p.ends_with('.')))
    {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63
            && label.as_bytes().first().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && label.as_bytes().last().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && label.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

impl Route {
    pub(crate) fn approved(origin: &str, addresses: &[String]) -> Result<Self> {
        // Bare canonical HTTPS DNS origin only. The parent host must perform
        // DNS/consent before handing a lease here; this process never resolves.
        let uri: Uri = origin.parse().map_err(|_| Failure::Route)?;
        let authority = uri.authority().ok_or(Failure::Route)?;
        let host = authority.host();
        let port = authority.port_u16().unwrap_or(443);
        let exact = if port == 443 { format!("https://{host}") } else { format!("https://{host}:{port}") };
        if !canonical_host(host) || port == 0 || origin != exact || !(1..=16).contains(&addresses.len()) {
            return Err(Failure::Route);
        }
        let mut seen = BTreeSet::new();
        let mut pinned = Vec::with_capacity(addresses.len());
        for item in addresses {
            let ip: IpAddr = item.parse().map_err(|_| Failure::Route)?;
            if item != &ip.to_string() || !public(ip) || !seen.insert(ip) {
                return Err(Failure::Route);
            }
            pinned.push(SocketAddr::new(ip, port));
        }
        Ok(Self { origin: exact, host: host.into(), port, addresses: pinned, https: true })
    }

    #[cfg(test)]
    pub(crate) fn fixture(addr: SocketAddr, tls: bool) -> Self {
        assert!(addr.ip().is_loopback());
        let host = if tls { "fixture.invalid".to_owned() } else { addr.ip().to_string() };
        let scheme = if tls { "https" } else { "http" };
        Self { origin: format!("{scheme}://{host}:{}", addr.port()), host,
            port: addr.port(), addresses: vec![addr], https: tls }
    }

    #[cfg(test)]
    pub(crate) fn fixture_origin(&self) -> &str { &self.origin }

    #[cfg(test)]
    pub(crate) fn matches_fixture(&self, origin: &str, addresses: &[String]) -> bool {
        self.origin == origin && self.addresses.len() == 1
            && addresses == [self.addresses[0].ip().to_string()]
            && self.addresses[0].ip().is_loopback()
    }

    // One private Agent per request, bound to one closed resource. Never
    // share a connection/redirect/ambient proxy with another lease/purpose.
    fn agent(&self, resource: Resource, budget: Duration) -> Result<Agent> {
        if budget.is_zero() {
            return Err(Failure::Deadline);
        }
        let phase = Some(budget.min(Duration::from_secs(30)));
        // New private Agent per round; no pool reuse across round or lease.
        let cfg = Agent::config_builder()
            .https_only(self.https)
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .save_redirect_history(false)
            .max_idle_connections(0)
            .max_idle_connections_per_host(0)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(budget))
            .timeout_connect(phase)
            .timeout_send_request(phase)
            .timeout_send_body(phase)
            .timeout_recv_response(phase)
            .timeout_recv_body(phase)
            .timeout_per_read(phase)
            .timeout_per_write(phase)
            .build();
        let resolver = PinnedResolver { host: self.host.clone(), port: self.port,
            addresses: self.addresses.clone(), https: self.https, resource };
        Ok(Agent::with_parts(cfg, DefaultConnector::new(), resolver))
    }

    pub(crate) fn post(&self, secret: &Secret, body: &[u8], budget: Duration) -> Result<Zeroizing<Vec<u8>>> {
        if body.is_empty() || body.len() > MAX_BODY || secret.contains(body) {
            return Err(Failure::Limit);
        }
        let agent = self.agent(Resource::Responses, budget)?;
        let response = agent.post(format!("{}{}", self.origin, Resource::Responses.path()))
            .header(header::AUTHORIZATION, secret.auth()?)
            .header(header::ACCEPT, "application/json")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::CONNECTION, "close")
            .send(body)
            .map_err(network_error)?;
        read_response(response, secret)
    }

    // Fixed catalog-only GET. No request body, model, prompt, tool or
    // fallback POST; this does not accept an arbitrary path or method.
    pub(crate) fn get_models(&self, secret: &Secret, budget: Duration) -> Result<Zeroizing<Vec<u8>>> {
        let agent = self.agent(Resource::Models, budget)?;
        let response = agent.get(format!("{}{}", self.origin, Resource::Models.path()))
            .header(header::AUTHORIZATION, secret.auth()?)
            .header(header::ACCEPT, "application/json")
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::CONNECTION, "close")
            .call()
            .map_err(network_error)?;
        // A successful list must not advertise continuation or a partial
        // range in HTTP metadata. Reject any occurrence without parsing or
        // following links; status precedence and Responses POST stay exact.
        if response.status().as_u16() == 200
            && (response.headers().contains_key(header::LINK)
                || response.headers().contains_key(header::CONTENT_RANGE)) {
            return Err(Failure::Response);
        }
        read_response(response, secret)
    }
}

fn read_response(mut response: ureq::http::Response<ureq::Body>, secret: &Secret)
    -> Result<Zeroizing<Vec<u8>>>
{
    match response.status().as_u16() {
        200 => (),
        401 | 403 => return Err(Failure::Unauthorized),
        429 => return Err(Failure::RateLimited),
        _ => return Err(Failure::HttpStatus),
    }
    let length = framing(response.headers())?;
    let bytes = Zeroizing::new(response.body_mut().with_config()
        .limit((MAX_BODY + 1) as u64).read_to_vec().map_err(network_error)?);
    if bytes.len() > MAX_BODY || length.is_some_and(|n| n != bytes.len()) || bytes.is_empty() {
        return Err(Failure::Framing);
    }
    if secret.contains(&bytes) {
        return Err(Failure::Response);
    }
    Ok(bytes)
}


fn network_error(error: Error) -> Failure {
    match error {
        Error::Timeout(_) => Failure::Deadline,
        Error::BodyExceedsLimit(_) => Failure::Limit,
        _ => Failure::Network,
    }
}

fn one<'a>(headers: &'a HeaderMap, name: header::HeaderName) -> Result<Option<&'a str>> {
    let mut all = headers.get_all(name).iter();
    let first = all.next().map(|v| v.to_str().map_err(|_| Failure::Framing)).transpose()?;
    if all.next().is_some() { return Err(Failure::Framing); }
    Ok(first)
}

fn framing(headers: &HeaderMap) -> Result<Option<usize>> {
    if !one(headers, header::CONTENT_TYPE)?.is_some_and(|v| {
        // Intentionally only the closed JSON media types this V1 supports.
        v.eq_ignore_ascii_case("application/json") || v.eq_ignore_ascii_case("application/json; charset=utf-8")
    }) || one(headers, header::CONTENT_ENCODING)?.is_some_and(|v| !v.eq_ignore_ascii_case("identity"))
    {
        return Err(Failure::Framing);
    }
    let length = one(headers, header::CONTENT_LENGTH)?;
    let transfer = one(headers, header::TRANSFER_ENCODING)?;
    match (length, transfer) {
        (Some(n), None) => {
            let n: usize = n.parse().map_err(|_| Failure::Framing)?;
            if !(1..=MAX_BODY).contains(&n) || length != Some(n.to_string().as_str()) {
                return Err(Failure::Framing);
            }
            Ok(Some(n))
        }
        (None, Some(t)) if t.eq_ignore_ascii_case("chunked") => Ok(None),
        // No close-delimited body, mixed length/transfer, or other coding.
        _ => Err(Failure::Framing),
    }
}

struct PinnedResolver {
    host: String,
    port: u16,
    addresses: Vec<SocketAddr>,
    https: bool,
    resource: Resource,
}

impl fmt::Debug for PinnedResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PinnedResolver")
    }
}
impl Resolver for PinnedResolver {
    fn resolve(&self, uri: &Uri, _: &ureq::config::Config, _: NextTimeout) -> std::result::Result<ResolvedSocketAddrs, Error> {
        let scheme = if self.https { "https" } else { "http" };
        let default_port = if self.https { 443 } else { 80 };
        if uri.scheme_str() != Some(scheme) || uri.host() != Some(self.host.as_str())
            || uri.port_u16().unwrap_or(default_port) != self.port || uri.path_and_query().map(|x| x.as_str()) != Some(self.resource.path())
        { return Err(Error::HostNotFound); }
        let mut result = self.empty();
        for &address in &self.addresses { result.push(address); }
        Ok(result)
    }
}
