// Code generated — DO NOT EDIT.

use super::providers::ProviderName;

/// Carried input: a request variant that carries text only (ADR-096).
pub const TEXT_ONLY: &str = "TextOnly";
/// Carried input: a request variant that carries reference images (ADR-096).
pub const WITH_REFERENCE_IMAGES: &str = "WithReferenceImages";
/// Carried input: a video request variant that carries a seed frame (ADR-096).
pub const WITH_SEED_FRAME: &str = "WithSeedFrame";
/// Carried input: a video request variant that carries a last frame (ADR-096).
pub const WITH_LAST_FRAME: &str = "WithLastFrame";

// Image request shapes: each names one request body (ADR-096).
pub const INLINE_PARTS: &str = "InlineParts";
pub const JSON_GENERATIONS_OPENAI: &str = "JSONGenerationsOpenAI";
pub const MULTIPART_FORM: &str = "MultipartForm";
pub const JSON_INLINE_REFS: &str = "JSONInlineRefs";
pub const JSON_GENERATIONS: &str = "JSONGenerations";
pub const JSON_GENERATIONS_INPUT_REFS: &str = "JSONGenerationsInputRefs";

/// One wire request of an image or video config, keyed by the inputs it
/// carries (ADR-096). `shape` is empty on a video variant; an empty
/// `endpoint` means the provider's main endpoint template. `carries` lists
/// the carried inputs; a first-and-last-frame variant carries two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestVariant {
    pub carries: &'static [&'static str],
    pub shape: &'static str,
    pub endpoint: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageModelDef {
    pub model_id: &'static str,
    pub label: &'static str,
    pub aspect_ratios: &'static [&'static str],
    pub image_sizes: &'static [&'static str],
    /// Images llmkit serializes when the wire shape fixes the count
    /// (e.g. Grok's single-seed slot); 0 = no llmkit limit, the provider
    /// decides volume (BUG-011).
    pub max_input_images: i64,
    /// Whether llmkit sends Image Parts for this model (BUG-096); None =
    /// unknown (decision 009). `Some(false)` rejects them only when the
    /// config's `ignores_unsupported` lists "Image".
    pub supports_image_input: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageGenDef {
    pub output_mode: &'static str,
    /// Response wire family selecting the response parser (BUG-024).
    pub response_shape: &'static str,
    /// Dotted-from-root usage-token paths; empty when unreported.
    pub usage_input_path: &'static str,
    pub usage_output_path: &'static str,
    pub usage_reasoning_path: &'static str,
    /// Provider-reported cost, in the unit `usage_cost_scale` converts; empty when unreported.
    pub usage_cost_path: &'static str,
    /// `data[]` entry key that names the image type; empty when the reply names none.
    pub mime_type_field: &'static str,
    /// One request per carried input, TextOnly first (ADR-096).
    pub variants: &'static [RequestVariant],
    /// Options this provider silently ignores when the model lacks them,
    /// from "Image". Only for these does a model's
    /// `Some(false)` reject the request before send.
    pub ignores_unsupported: &'static [&'static str],
    pub models: &'static [ImageModelDef],
}

static GOOGLE_IMAGE_MODELS: &[ImageModelDef] = &[
    ImageModelDef {
        model_id: "gemini-3-pro-image",
        label: "Nano Banana Pro",
        aspect_ratios: &[
            "16:9", "1:1", "21:9", "2:3", "3:2", "3:4", "4:3", "4:5", "5:4", "9:16",
        ],
        image_sizes: &["1K", "2K", "4K"],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gemini-nano-banana-2.1",
        label: "Nano Banana 2.1",
        aspect_ratios: &[
            "16:9", "1:1", "1:4", "1:8", "21:9", "2:3", "3:2", "3:4", "4:1", "4:3", "4:5", "5:4",
            "8:1", "9:16",
        ],
        image_sizes: &["1K", "2K", "4K"],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gemini-nano-banana-3",
        label: "Nano Banana 3",
        aspect_ratios: &[
            "16:9", "1:1", "1:4", "1:8", "21:9", "2:3", "3:2", "3:4", "4:1", "4:3", "4:5", "5:4",
            "8:1", "9:16",
        ],
        image_sizes: &["1K", "2K", "4K", "8K"],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
];

static GOOGLE_IMAGE_GEN: ImageGenDef = ImageGenDef {
    output_mode: "Base64Inline",
    response_shape: "GoogleParts",
    usage_input_path: "usageMetadata.promptTokenCount",
    usage_output_path: "usageMetadata.candidatesTokenCount",
    usage_reasoning_path: "usageMetadata.thoughtsTokenCount",
    usage_cost_path: "",
    mime_type_field: "",
    variants: &[
        RequestVariant {
            carries: &["TextOnly"],
            shape: "InlineParts",
            endpoint: "",
        },
        RequestVariant {
            carries: &["WithReferenceImages"],
            shape: "InlineParts",
            endpoint: "",
        },
    ],
    ignores_unsupported: &[],
    models: GOOGLE_IMAGE_MODELS,
};

static GROK_IMAGE_MODELS: &[ImageModelDef] = &[
    ImageModelDef {
        model_id: "grok-imagine-image-2.0",
        label: "Grok Imagine Image 2.0",
        aspect_ratios: &[
            "16:9", "19.5:9", "1:1", "1:2", "20:9", "21:9", "2:1", "2:3", "3:2", "3:4", "4:3",
            "9:16", "9:19.5", "9:20", "auto",
        ],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "grok-imagine-image-quality",
        label: "Grok Imagine Quality",
        aspect_ratios: &[
            "16:9", "19.5:9", "1:1", "1:2", "20:9", "2:1", "2:3", "3:2", "3:4", "4:3", "9:16",
            "9:19.5", "9:20", "auto",
        ],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
];

static GROK_IMAGE_GEN: ImageGenDef = ImageGenDef {
    output_mode: "Base64Inline",
    response_shape: "DataArrayB64Json",
    usage_input_path: "",
    usage_output_path: "",
    usage_reasoning_path: "",
    usage_cost_path: "usage.cost_in_usd_ticks",
    mime_type_field: "mime_type",
    variants: &[
        RequestVariant {
            carries: &["TextOnly"],
            shape: "JSONInlineRefs",
            endpoint: "/v1/images/generations",
        },
        RequestVariant {
            carries: &["WithReferenceImages"],
            shape: "JSONInlineRefs",
            endpoint: "/v1/images/edits",
        },
    ],
    ignores_unsupported: &[],
    models: GROK_IMAGE_MODELS,
};

static OPENAI_IMAGE_MODELS: &[ImageModelDef] = &[
    ImageModelDef {
        model_id: "gpt-image-1",
        label: "GPT Image 1",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-1-mini",
        label: "GPT Image 1 Mini",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-1.5",
        label: "GPT Image 1.5",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-2",
        label: "GPT Image 2",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-2.5-flare",
        label: "GPT Image 2.5 Flare",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-2.5-sunburst",
        label: "GPT Image 2.5 Sunburst",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-2.6-flare",
        label: "GPT Image 2.6 Flare",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "gpt-image-2.6-sunburst",
        label: "GPT Image 2.6 Sunburst",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
];

static OPENAI_IMAGE_GEN: ImageGenDef = ImageGenDef {
    output_mode: "Base64Inline",
    response_shape: "DataArrayB64Json",
    usage_input_path: "usage.input_tokens",
    usage_output_path: "usage.output_tokens",
    usage_reasoning_path: "",
    usage_cost_path: "",
    mime_type_field: "",
    variants: &[
        RequestVariant {
            carries: &["TextOnly"],
            shape: "JSONGenerationsOpenAI",
            endpoint: "/v1/images/generations",
        },
        RequestVariant {
            carries: &["WithReferenceImages"],
            shape: "MultipartForm",
            endpoint: "/v1/images/edits",
        },
    ],
    ignores_unsupported: &[],
    models: OPENAI_IMAGE_MODELS,
};

static OPENROUTER_IMAGE_MODELS: &[ImageModelDef] = &[
    ImageModelDef {
        model_id: "bytedance-seed/seedream-4.5",
        label: "Seedream 4.5",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "bytedance-seed/seedream-5-0-flash",
        label: "Seedream 5.0 Flash",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "google/gemini-2.5-flash-image",
        label: "Nano Banana (Gemini 2.5 Flash Image)",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "google/gemini-3-pro-image",
        label: "Nano Banana Pro (Gemini 3 Pro Image)",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "google/gemini-3.1-flash-image",
        label: "Nano Banana 2 (Gemini 3.1 Flash Image)",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "google/gemini-3.1-flash-lite-image",
        label: "Nano Banana 2 Lite (Gemini 3.1 Flash Lite Image)",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "google/gemini-nano-banana-2.1",
        label: "Nano Banana 2.1",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "meta/muse-image",
        label: "Muse Image",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(false),
    },
    ImageModelDef {
        model_id: "openai/gpt-5-image",
        label: "GPT-5 Image",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "openai/gpt-5-image-mini",
        label: "GPT-5 Image Mini",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "openai/gpt-5.4-image-2",
        label: "GPT-5.4 Image 2",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "openai/gpt-image-2",
        label: "GPT Image 2",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "openai/gpt-image-2.5-sunburst",
        label: "GPT Image 2.5 Sunburst",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
    ImageModelDef {
        model_id: "tencent/hy-image-v3.5-preview",
        label: "Hy Image 3.5 Preview",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(true),
    },
];

static OPENROUTER_IMAGE_GEN: ImageGenDef = ImageGenDef {
    output_mode: "Base64Inline",
    response_shape: "DataArrayB64Json",
    usage_input_path: "usage.prompt_tokens",
    usage_output_path: "usage.completion_tokens",
    usage_reasoning_path: "",
    usage_cost_path: "usage.cost",
    mime_type_field: "media_type",
    variants: &[
        RequestVariant {
            carries: &["TextOnly"],
            shape: "JSONGenerations",
            endpoint: "/v1/images",
        },
        RequestVariant {
            carries: &["WithReferenceImages"],
            shape: "JSONGenerationsInputRefs",
            endpoint: "/v1/images",
        },
    ],
    ignores_unsupported: &[],
    models: OPENROUTER_IMAGE_MODELS,
};

static RECRAFT_IMAGE_MODELS: &[ImageModelDef] = &[
    ImageModelDef {
        model_id: "recraftv3",
        label: "Recraft V3",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(false),
    },
    ImageModelDef {
        model_id: "recraftv3_vector",
        label: "Recraft V3 (vector / SVG)",
        aspect_ratios: &[],
        image_sizes: &[],
        max_input_images: 0,
        supports_image_input: Some(false),
    },
];

static RECRAFT_IMAGE_GEN: ImageGenDef = ImageGenDef {
    output_mode: "Base64Inline",
    response_shape: "DataArrayB64Json",
    usage_input_path: "",
    usage_output_path: "",
    usage_reasoning_path: "",
    usage_cost_path: "",
    mime_type_field: "",
    variants: &[RequestVariant {
        carries: &["TextOnly"],
        shape: "JSONGenerations",
        endpoint: "/v1/images/generations",
    }],
    ignores_unsupported: &[],
    models: RECRAFT_IMAGE_MODELS,
};

pub fn image_gen_config(provider: ProviderName) -> Option<&'static ImageGenDef> {
    match provider {
        ProviderName::Google => Some(&GOOGLE_IMAGE_GEN),
        ProviderName::Grok => Some(&GROK_IMAGE_GEN),
        ProviderName::OpenAI => Some(&OPENAI_IMAGE_GEN),
        ProviderName::Openrouter => Some(&OPENROUTER_IMAGE_GEN),
        ProviderName::Recraft => Some(&RECRAFT_IMAGE_GEN),
        _ => None,
    }
}
