use serde_json::{json, Value};

use crate::error::Error;
use crate::http::post_json;
use crate::middleware::{fire_post, fire_pre, set_event_error, Event, MiddlewareOp};
use crate::options::SendOptions;
use crate::paths::extract_string_path;
use crate::providers::generated::caching::{caching_config, CachingMode};
use crate::providers::generated::providers::ProviderSpec;
use crate::providers::generated::request::SystemPlacement;
use crate::request::system_placement_for;
use crate::types::Provider;

/// Applies the provider's caching mode to an encoded body when caching is on.
/// `model` is the request's resolved model: a resource cache is created for it.
pub async fn apply_caching(
    body: &mut Value,
    provider: &Provider,
    model: &str,
    options: &SendOptions,
    config: &ProviderSpec,
) -> Result<(), Error> {
    if !options.caching {
        return Ok(());
    }

    let caching = caching_config(provider.name).ok_or_else(|| Error::Validation {
        field: "caching".into(),
        message: format!("not supported by {:?}", provider.name),
    })?;

    match caching.mode {
        CachingMode::AutomaticCaching => Ok(()),
        CachingMode::ExplicitCaching => apply_explicit_caching(body, caching.control_type, config),
        CachingMode::ResourceCaching => {
            apply_resource_caching(body, provider, model, options, config).await
        }
    }
}

fn apply_explicit_caching(
    body: &mut Value,
    control_type: &str,
    config: &ProviderSpec,
) -> Result<(), Error> {
    let Some(root) = body.as_object_mut() else {
        return Ok(());
    };
    match system_placement_for(config.name) {
        SystemPlacement::TopLevelField => {
            let Some(system) = root
                .get("system")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                return Ok(());
            };
            root.insert(
                "system".into(),
                json!([{
                    "type": "text",
                    "text": system,
                    "cache_control": {"type": control_type}
                }]),
            );
        }
        SystemPlacement::MessageInArray => {
            let Some(messages) = root.get_mut("messages").and_then(Value::as_array_mut) else {
                return Ok(());
            };
            for message in messages.iter_mut().rev() {
                let Some(object) = message.as_object_mut() else {
                    continue;
                };
                if object.get("role").and_then(Value::as_str) == Some("system") {
                    if let Some(content) = object
                        .get("content")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                    {
                        object.insert(
                            "content".into(),
                            json!([{
                                "type": "text",
                                "text": content,
                                "cache_control": {"type": control_type}
                            }]),
                        );
                    }
                    break;
                }
            }
        }
        SystemPlacement::SiblingObject => {}
    }
    Ok(())
}

async fn apply_resource_caching(
    body: &mut Value,
    provider: &Provider,
    model: &str,
    options: &SendOptions,
    config: &ProviderSpec,
) -> Result<(), Error> {
    let caching = caching_config(provider.name)
        .and_then(|config| config.lifecycle)
        .ok_or_else(|| Error::Unsupported("resource caching requires lifecycle config".into()))?;

    let Some(root) = body.as_object_mut() else {
        return Ok(());
    };
    let Some(system_instruction) = root.get("system_instruction").cloned() else {
        return Ok(());
    };

    // The caller's whole seconds (check_cache_ttl), else the provider default.
    let ttl = match options.cache_ttl {
        Some(seconds) => seconds.to_string(),
        None => caching_config(provider.name)
            .map(|config| config.default_ttl.to_string())
            .unwrap_or_default(),
    };

    let mut create_url = format!(
        "{}{}",
        provider
            .base_url_override()
            .map(str::to_string)
            .unwrap_or_else(|| config.base_url.to_string()),
        caching.create_endpoint,
    );
    // The key goes in the URL only for a query-param provider; every other
    // scheme sends it in a header, below (BUG-059).
    if matches!(
        crate::auth_scheme(provider.name),
        crate::AuthScheme::QueryParamKey
    ) {
        create_url.push('?');
        create_url.push_str(config.auth_query_param);
        create_url.push('=');
        create_url.push_str(&provider.api_key);
    }

    let create_body = json!({
        "model": format!("models/{model}"),
        "ttl": format!("{ttl}s"),
        "contents": [{"role": "user", "parts": [{"text": "cache"}]}],
        "systemInstruction": system_instruction,
    });

    let base_event = Event {
        op: MiddlewareOp::CacheCreate,
        provider: format!("{:?}", provider.name),
        model: model.to_string(),
        ..Event::default()
    };
    let start = crate::clock::Instant::now();
    fire_pre(&options.middleware, &base_event)?;

    // The provider's auth header, then the caller's custom headers; a caller
    // header never replaces the auth header (ADR-052).
    let headers = crate::request::send_headers(provider, config, &[]);
    let outcome: Result<String, Error> = (async {
        let (status, response_body) =
            post_json(&create_url, provider.timeout, create_body, &headers).await?;
        if !status.is_success() {
            return Err(crate::response::parse_api_error(
                provider,
                status.as_u16(),
                &response_body,
            ));
        }
        let parsed: Value = serde_json::from_str(&response_body)?;
        let resource_id = extract_string_path(&parsed, caching.response_id_path);
        if resource_id.is_empty() {
            return Err(Error::Unsupported("cache create: empty resource ID".into()));
        }
        Ok(resource_id)
    })
    .await;

    let mut post_event = base_event.clone();
    post_event.duration = Some(start.elapsed());
    if let Err(err) = &outcome {
        set_event_error(&mut post_event, err);
    }
    fire_post(&options.middleware, &post_event);

    let resource_id = outcome?;
    root.insert(
        caching.reference_field.to_string(),
        Value::String(resource_id),
    );
    root.remove("system_instruction");
    Ok(())
}

/// The one `cache_ttl` rule, read by text and the agent when they build their
/// send options: a TTL is positive whole seconds, because the cache create
/// call sends seconds (owner decision 2, HANDOFF-105 F3). `u32` already rules
/// out a negative or fractional TTL, so zero is what is left; before, zero was
/// sent as "0s". `None` is no TTL: the provider default applies.
pub(crate) fn check_cache_ttl(seconds: Option<u32>) -> Result<(), Error> {
    match seconds {
        Some(0) => Err(Error::Validation {
            field: "cache_ttl".into(),
            message: "must be a positive whole number of seconds, not 0".into(),
        }),
        _ => Ok(()),
    }
}
