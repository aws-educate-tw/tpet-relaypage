locals {
  register_tools = var.agentcore == null ? false : var.agentcore.enabled
  relaypage_tools = {
    publish_html      = "Publish a static HTML page."
    begin_video       = "Prepare a private staging upload."
    publish_video     = "Publish a completed video upload."
    get_artifact      = "Look up an artifact and its provenance."
    list_my_artifacts = "List artifacts requested by the current member."
    list_artifacts    = "List all artifacts as an administrator."
    revoke_artifact   = "Withdraw an artifact."
    update_expiration = "Change an artifact deadline."
  }
}

data "aws_caller_identity" "agentcore" {
  count = local.register_tools ? 1 : 0
}

resource "aws_iam_role_policy" "agentcore_invoke" {
  count = local.register_tools ? 1 : 0
  name  = "${local.name}-${var.aws_region}-invoke-tools"
  role  = var.agentcore.role_name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = "lambda:InvokeFunction"
      Resource = module.tools[0].lambda_function_arn
    }]
  })

  lifecycle {
    precondition {
      condition     = var.agentcore.gateway_arn == "arn:aws:bedrock-agentcore:${var.aws_region}:${data.aws_caller_identity.agentcore[0].account_id}:gateway/${var.agentcore.gateway_id}"
      error_message = "Use an existing Gateway in this account and region."
    }
  }
}

resource "aws_bedrockagentcore_gateway_target" "relaypage" {
  count              = local.register_tools ? 1 : 0
  name               = "Relaypage"
  gateway_identifier = var.agentcore.gateway_id
  target_configuration {
    mcp {
      lambda {
        lambda_arn = module.tools[0].lambda_function_arn
        tool_schema {
          dynamic "inline_payload" {
            for_each = { for key, details in local.relaypage_tools : key => details if key != "list_artifacts" || length(var.agentcore.admins) > 0 }
            content {
              name        = inline_payload.key
              description = "${inline_payload.value} Only the trusted host may supply the signed arguments."
              input_schema {
                type = "object"
                dynamic "property" {
                  for_each = toset(["actor_sub", "payload", "signature"])
                  content {
                    name     = property.value
                    type     = "string"
                    required = true
                  }
                }
              }
            }
          }
        }
      }
    }
  }

  credential_provider_configuration {
    gateway_iam_role {}
  }
  depends_on = [aws_iam_role_policy.agentcore_invoke]
}
