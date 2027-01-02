mock_provider "aws" {
  override_during = plan
  mock_resource "aws_s3_bucket" {
    defaults = { arn = "arn:aws:s3:::relaypage-example" }
  }
  mock_resource "aws_dynamodb_table" {
    defaults = { arn = "arn:aws:dynamodb:us-west-2:000000000000:table/example" }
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

run "no_catalog" {
  command = plan
  variables { agentcore = null }
  assert {
    condition = (
      length(aws_dynamodb_table.catalog) == 0 && length(aws_dynamodb_table.receipts) == 0 &&
      length(module.tools) == 0 && !contains(keys(aws_iam_role.function), "tools") &&
      !contains(keys(local.environments.gateway), "RELAYPAGE_TABLE") &&
      !contains(keys(local.environments.cleanup), "RELAYPAGE_TABLE")
    )
    error_message = "Keep existing stacks independent of the optional catalog."
  }
}

run "private_catalog" {
  command = plan
  variables { public_enabled = true }
  assert {
    condition = (
      alltrue([for table in [aws_dynamodb_table.catalog[0], aws_dynamodb_table.receipts[0]] :
        table.billing_mode == "PAY_PER_REQUEST" && table.hash_key == "id" &&
        one(table.ttl).enabled && one(table.ttl).attribute_name == "ttl"
      ]) &&
      aws_dynamodb_table.catalog[0].deletion_protection_enabled &&
      toset([for index in aws_dynamodb_table.catalog[0].global_secondary_index :
        index.name if index.projection_type == "KEYS_ONLY"
      ]) == toset(["due", "owner-created"])
    )
    error_message = "Protect the catalog, use minimal indexes and expire both kinds of records by TTL."
  }
  assert {
    condition = (
      local.tools_concurrency == 0 && contains(keys(aws_iam_role_policy.logs), "tools") &&
      local.environments.gateway.RELAYPAGE_TABLE == local.tools_env.RELAYPAGE_TABLE &&
      local.environments.cleanup.RELAYPAGE_TABLE == local.tools_env.RELAYPAGE_TABLE &&
      local.tools_env.RELAYPAGE_RECEIPTS == aws_dynamodb_table.receipts[0].name &&
      !jsondecode(local.tools_env.RELAYPAGE_TOOLS).public_enabled &&
      !contains(keys(local.tools_env), "RELAYPAGE_PUBLISHERS") &&
      module.tools[0].lambda_function_name == "relaypage-test-tools-image" &&
      strcontains(aws_ecr_repository_policy.runtime.policy, ":function:relaypage-test-tools-image")
    )
    error_message = "Separate the tools function and keep public tools disabled by default."
  }
  assert {
    condition = (
      aws_iam_role_policy.tools_content[0].policy == aws_iam_role_policy.gateway.policy &&
      jsondecode(aws_iam_role_policy.gateway_catalog[0].policy).Statement[0].Action == "dynamodb:GetItem" &&
      endswith(jsondecode(aws_iam_role_policy.cleanup_catalog[0].policy).Statement[1].Resource, "/index/due") &&
      endswith(jsondecode(aws_iam_role_policy.tools_catalog[0].policy).Statement[1].Resource, "/index/owner-created") &&
      jsondecode(aws_iam_role_policy.tools_catalog[0].policy).Statement[2].Action == "dynamodb:PutItem"
    )
    error_message = "Limit read, cleanup and tool permissions to their respective operations."
  }
}

run "require_site_public_switch" {
  command = plan
  variables { agentcore = merge(var.agentcore, { public_enabled = true }) }
  assert {
    condition     = !jsondecode(local.tools_env.RELAYPAGE_TOOLS).public_enabled
    error_message = "The global private setting must override any grants."
  }
}

run "allow_explicit_public_switches" {
  command = plan
  variables {
    public_enabled = true
    agentcore      = merge(var.agentcore, { public_enabled = true })
  }
  assert {
    condition     = jsondecode(local.tools_env.RELAYPAGE_TOOLS).public_enabled
    error_message = "Pass an explicitly enabled public setting to the tools runtime."
  }
}

run "reject_group_mismatch" {
  command = plan
  variables { group = "other" }
  expect_failures = [var.agentcore]
}
