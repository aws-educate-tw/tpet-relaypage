mock_provider "aws" {
  override_during = plan
  mock_data "aws_caller_identity" {
    defaults = { account_id = "000000000000" }
  }
  mock_resource "aws_ecr_repository" {
    defaults = { repository_url = "registry.example.org/test" }
  }
  mock_resource "aws_apigatewayv2_api" {
    defaults = {
      api_endpoint  = "https://viewer.example.org"
      execution_arn = "arn:aws:execute-api:us-west-2::example"
    }
  }
}
mock_provider "docker" {
  override_during = plan
  mock_resource "docker_registry_image" {
    defaults = { sha256_digest = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
  }
}
override_module {
  target          = module.tools
  override_during = plan
  outputs         = { lambda_function_arn = "arn:aws:lambda:us-west-2:000000000000:function:tools" }
}

variables {
  aws_region     = "us-west-2"
  environment    = "test"
  issuer         = "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_Example"
  cognito_domain = "https://login.example.org"
  client_id      = "exampleclient"
  group          = "readers"
  publishers     = {}
  agentcore = {
    gateway_id       = "example-abcdefghij"
    gateway_arn      = "arn:aws:bedrock-agentcore:us-west-2:000000000000:gateway/example-abcdefghij"
    role_name        = "example-role"
    policy_engine_id = "example_Engine-abcdefghij"
    client_id        = "examplehost"
    workspace        = "TEAM"
    agent            = "example"
    public_key       = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    member_group     = "readers"
    admins           = ["bob"]
  }
}

run "staged" {
  command = plan
  assert {
    condition = (
      local.tools_concurrency == 0 &&
      !var.agentcore.public_enabled &&
      length(aws_iam_role_policy.agentcore_invoke) == 0 &&
      length(aws_bedrockagentcore_gateway_target.relaypage) == 0 &&
      length(aws_bedrockagentcore_policy.relaypage_permit) == 0
    )
    error_message = "Staging must not enable tools or grant invocation."
  }
}

run "enabled" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { enabled = true })
  }

  assert {
    condition = (
      local.tools_concurrency == -1 &&
      aws_iam_role_policy.agentcore_invoke[0].role == "example-role" &&
      jsondecode(aws_iam_role_policy.agentcore_invoke[0].policy).Statement == [{
        Action = "lambda:InvokeFunction", Effect = "Allow", Resource = module.tools[0].lambda_function_arn
      }] &&
      length(aws_bedrockagentcore_gateway_target.relaypage[0].target_configuration[0].mcp[0].lambda[0].tool_schema[0].inline_payload) == 8 &&
      alltrue([for t in aws_bedrockagentcore_gateway_target.relaypage[0].target_configuration[0].mcp[0].lambda[0].tool_schema[0].inline_payload :
        toset([for p in t.input_schema[0].property : p.name if p.required && p.type == "string"]) == toset(["actor_sub", "payload", "signature"])
      ])
    )
    error_message = "Only the dedicated Lambda and signed schema may be exposed."
  }

  assert {
    condition = (
      length(aws_bedrockagentcore_policy.relaypage_permit) == 2 &&
      length(aws_bedrockagentcore_policy.relaypage_guard) == 2 &&
      alltrue([for key, s in local.relaypage_scope :
        strcontains(aws_bedrockagentcore_policy.relaypage_guard[key].definition[0].cedar[0].statement, "unless ${s.guard}") &&
        strcontains(aws_bedrockagentcore_policy.relaypage_permit[key].definition[0].cedar[0].statement, "when ${s.guard}") &&
        strcontains(s.guard, "context.input.actor_sub == principal.id") &&
        strcontains(s.guard, "principal.getTag(\"client_id\") == \"examplehost\"")
      ]) &&
      !strcontains(local.relaypage_scope.member.actions, "Relaypage___list_artifacts") &&
      !strcontains(local.relaypage_scope.member.guard, ".contains(principal.id)") &&
      strcontains(local.relaypage_scope.member.guard, "principal.id != \"\"") &&
      local.relaypage_scope.admin.actions == "AgentCore::Action::\"Relaypage___list_artifacts\"" &&
      strcontains(local.relaypage_scope.admin.guard, "[\"bob\"].contains(principal.id)")
    )
    error_message = "Bind all access to the verified caller, client and exact tool scope."
  }
}

run "no_admin" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { enabled = true, admins = [] })
  }
  assert {
    condition = (
      !contains(keys(aws_bedrockagentcore_policy.relaypage_permit), "admin") &&
      !contains(keys(aws_bedrockagentcore_policy.relaypage_guard), "admin") &&
      !contains([for tool in aws_bedrockagentcore_gateway_target.relaypage[0].target_configuration[0].mcp[0].lambda[0].tool_schema[0].inline_payload : tool.name], "list_artifacts")
    )
    error_message = "Without administrators the admin list must always be denied."
  }
}

run "reject_blank_member_group" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { member_group = "" })
  }
  expect_failures = [var.agentcore]
}

run "reject_blank_admin" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { admins = [""] })
  }
  expect_failures = [var.agentcore]
}

run "reject_oversized_admin_list" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { admins = [for i in range(11) : "admin-${i}"] })
  }
  expect_failures = [var.agentcore]
}

run "wrong_account" {
  command = plan
  variables {
    agentcore = merge(var.agentcore, { enabled = true, gateway_arn = replace(var.agentcore.gateway_arn, "000000000000", "111111111111") })
  }
  expect_failures = [aws_iam_role_policy.agentcore_invoke]
}
