use agentik_sdk::model::ModelInfo;

pub fn dummy_model_info(name: &str) -> ModelInfo {
    ModelInfo {
        model_name: name.into(),
        provider_id: uuid::Uuid::nil(),
        context_length: 4096,
        max_output_tokens: 1024,
        vision_ability: true,
        supports_function_calling: true,
        supports_streaming: true,
        supports_thinking: false,
        thinking_enabled: false,
        max_reasoning_effort: None,
        reasoning_effort: None,
        thinking_required: false,
        thinking_budget: None,
        input_token_price: 1.0,
        output_token_price: 2.0,
        custom: false,
    }
}
