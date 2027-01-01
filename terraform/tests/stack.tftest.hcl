mock_provider "aws" {
  mock_resource "aws_ecr_repository" {
    defaults = { repository_url = "registry.example.org/relaypage-test" }
  }
  mock_data "aws_partition" {
    defaults = { partition = "aws" }
  }

  override_during = plan

  mock_resource "aws_s3_bucket" {
    defaults = {
      id  = "relaypage-example"
      arn = "arn:aws:s3:::relaypage-example"
    }
  }

  mock_resource "aws_apigatewayv2_api" {
    defaults = {
      api_endpoint  = "https://viewer.example.org"
      execution_arn = "arn:aws:execute-api:us-west-2::example"
    }
  }

  mock_resource "aws_apigatewayv2_integration" {
    defaults = { id = "gateway" }
  }
}

variables {
  aws_region     = "us-west-2"
  environment    = "test"
  issuer         = "https://cognito-idp.us-west-2.amazonaws.com/us-west-2_Example"
  cognito_domain = "https://login.example.org"
  client_id      = "exampleclient"
  group          = "readers"
  publishers     = { (sha256("test-only")) = false }
}

run "private_defaults" {
  command = plan

  assert {
    condition = (
      aws_s3_bucket_public_access_block.content.block_public_acls &&
      aws_s3_bucket_public_access_block.content.ignore_public_acls &&
      aws_s3_bucket_public_access_block.content.block_public_policy &&
      aws_s3_bucket_public_access_block.content.restrict_public_buckets &&
      !aws_s3_bucket.content.force_destroy &&
      one(aws_s3_bucket_ownership_controls.content.rule).object_ownership == "BucketOwnerEnforced" &&
      one(one(aws_s3_bucket_server_side_encryption_configuration.content.rule).apply_server_side_encryption_by_default).sse_algorithm == "AES256" &&
      jsondecode(aws_s3_bucket_policy.tls.policy).Statement[0].Condition.Bool["aws:SecureTransport"] == "false"
    )
    error_message = "Storage must be private, encrypted, TLS-only and protected from forced emptying."
  }

  assert {
    condition = (
      length(aws_s3_bucket_lifecycle_configuration.content.rule) == 1 &&
      one(one(aws_s3_bucket_lifecycle_configuration.content.rule).filter).prefix == "stage/" &&
      one(one(aws_s3_bucket_lifecycle_configuration.content.rule).expiration).days == 1
    )
    error_message = "Only staging data should expire automatically by default."
  }

  assert {
    condition = (
      output.callback_url == "https://viewer.example.org/callback" &&
      local.environments.gateway.RELAYPAGE_PUBLIC_ENABLED == "false" &&
      local.environments.gateway.RELAYPAGE_GROUP == "readers" &&
      !contains(keys(local.environments.cleanup), "RELAYPAGE_PUBLISHERS") &&
      local.environments.cleanup.RELAYPAGE_CLEANUP == "true" &&
      aws_cloudwatch_event_rule.cleanup.schedule_expression == "rate(1 hour)" &&
      aws_apigatewayv2_integration.gateway.payload_format_version == "2.0"
    )
    error_message = "Check public access, routing and the separate cleanup runtime."
  }

  assert {
    condition = (
      aws_apigatewayv2_route.gateway.route_key == "$default" &&
      aws_apigatewayv2_route.media.route_key == "GET /media/{id}" &&
      aws_apigatewayv2_route.media.target == aws_apigatewayv2_route.gateway.target &&
      one(aws_apigatewayv2_stage.default.default_route_settings).throttling_rate_limit == 10 &&
      one(aws_apigatewayv2_stage.default.default_route_settings).throttling_burst_limit == 20 &&
      one(aws_apigatewayv2_stage.default.route_settings).route_key == aws_apigatewayv2_route.media.route_key &&
      one(aws_apigatewayv2_stage.default.route_settings).throttling_rate_limit == 4 &&
      one(aws_apigatewayv2_stage.default.route_settings).throttling_burst_limit == 40
    )
    error_message = "Media GETs need their own throttle and the same authorization gateway."
  }

  assert {
    condition = (
      !strcontains(aws_iam_role_policy.gateway.policy, "/archive/") &&
      jsondecode(aws_iam_role_policy.gateway.policy).Statement[2].Resource == "arn:aws:s3:::relaypage-example/stage/*" &&
      jsondecode(aws_iam_role_policy.cleanup.policy).Statement[0].Condition.StringEquals["s3:prefix"] == "live/" &&
      jsondecode(aws_iam_role_policy.cleanup.policy).Statement[2].Resource == "arn:aws:s3:::relaypage-example/archive/*"
    )
    error_message = "The viewer cannot read archives or delete live objects. Cleanup may write only to archive/."
  }
}

run "explicit_opt_ins" {
  command = plan

  variables {
    public_enabled         = true
    archive_retention_days = 30
    group                  = ""
  }

  assert {
    condition = (
      local.environments.gateway.RELAYPAGE_PUBLIC_ENABLED == "true" &&
      !contains(keys(local.environments.gateway), "RELAYPAGE_GROUP") &&
      anytrue([for rule in aws_s3_bucket_lifecycle_configuration.content.rule :
        one(rule.filter).prefix == "archive/" && one(rule.expiration).days == 30
      ])
    )
    error_message = "Public access, pool-wide access and archive expiration require explicit input."
  }
}

run "tune_media_only" {
  command = plan
  variables {
    media_throttle = { rate = 2, burst = 5 }
  }
  assert {
    condition = (
      one(aws_apigatewayv2_stage.default.route_settings).throttling_rate_limit == 2 &&
      one(aws_apigatewayv2_stage.default.route_settings).throttling_burst_limit == 5 &&
      one(aws_apigatewayv2_stage.default.default_route_settings).throttling_rate_limit == 10 &&
      one(aws_apigatewayv2_stage.default.default_route_settings).throttling_burst_limit == 20
    )
    error_message = "Tuning video delivery must preserve the throttle for other routes."
  }
}

run "reject_fractional_burst" {
  command = plan
  variables {
    media_throttle = { rate = 4, burst = 1.5 }
  }
  expect_failures = [var.media_throttle]
}

run "reject_raw_publisher" {
  command = plan
  variables {
    publishers = { invalid = true }
  }
  expect_failures = [var.publishers]
}

run "reject_insecure_login" {
  command = plan
  variables {
    cognito_domain = "http://login.example.org"
  }
  expect_failures = [var.cognito_domain]
}

run "reject_invalid_retention" {
  command = plan
  variables {
    archive_retention_days = 0
  }
  expect_failures = [var.archive_retention_days]
}

mock_provider "docker" {
  override_during = plan
  mock_resource "docker_registry_image" {
    defaults = { sha256_digest = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
  }
}

run "image_delivery" {
  override_resource {
    target          = module.function["gateway"].aws_lambda_function.this[0]
    override_during = plan
    values          = { invoke_arn = "arn:aws:apigateway:us-west-2:lambda:path/example" }
  }
  override_resource {
    target          = module.function["cleanup"].aws_lambda_function.this[0]
    override_during = plan
    values          = { arn = "arn:aws:lambda:us-west-2::function:relaypage-test-cleanup-image" }
  }

  command = plan
  assert {
    condition = (
      aws_ecr_repository.runtime.image_tag_mutability == "IMMUTABLE" &&
      docker_registry_image.runtime.keep_remotely &&
      one(docker_image.runtime.build).platform == "linux/arm64" &&
      one(docker_image.runtime.build).provenance == "false" &&
      contains(local.inputs, "src/main.rs") && contains(local.inputs, "src/viewer.html") &&
      terraform_data.release.triggers_replace == local.source_hash &&
      docker_image.runtime.triggers.source == docker_registry_image.runtime.triggers.source &&
      local.image_uri == "registry.example.org/relaypage-test@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    )
    error_message = "Both functions require one retained, digest-pinned arm64 image."
  }

  assert {
    condition = (
      aws_lambda_permission.gateway_image.function_name == "relaypage-test-gateway-image" &&
      aws_lambda_permission.cleanup_image.function_name == "relaypage-test-cleanup-image" &&
      aws_cloudwatch_event_target.cleanup.arn == module.function["cleanup"].lambda_function_arn &&
      aws_apigatewayv2_integration.gateway.integration_uri == module.function["gateway"].lambda_function_invoke_arn
    )
    error_message = "The HTTP API and schedule must call their respective functions."
  }
}

run "reject_mutable_image" {
  command = plan
  override_resource {
    target          = docker_registry_image.runtime
    override_during = plan
    values          = { sha256_digest = "latest" }
  }
  expect_failures = [docker_registry_image.runtime]
}

run "default_domain" {
  command = plan
  assert {
    condition = (
      output.url == "https://viewer.example.org" && output.cloudfront_domain_name == null &&
      length(aws_cloudfront_distribution.viewer) == 0 && length(aws_route53_record.viewer) == 0 &&
      !contains(keys(local.environments.gateway), "RELAYPAGE_EDGE")
    )
    error_message = "Without a domain, keep the generated endpoint and create no DNS or CDN resources."
  }
}

run "stage_external_dns" {
  command = plan
  variables {
    custom_domain              = "share.example.org"
    cloudfront_certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/00000000-0000-0000-0000-000000000000"
    stage_custom_domain        = true
  }
  assert {
    condition = (
      length(aws_cloudfront_distribution.viewer) == 1 && length(aws_route53_record.viewer) == 0 &&
      output.callback_url == "https://viewer.example.org/callback" &&
      local.environments.gateway.RELAYPAGE_URL == "https://viewer.example.org" &&
      local.environments.gateway.RELAYPAGE_EDGE == "false"
    )
    error_message = "Staging must keep login on the old host until external DNS is ready."
  }
}

run "custom_viewer" {
  command = plan
  variables {
    custom_domain              = "share.example.org"
    cloudfront_certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/00000000-0000-0000-0000-000000000000"
    route53_zone_name          = "example.org"
  }
  assert {
    condition = (
      output.url == "https://share.example.org" && output.callback_url == "${output.url}/callback" &&
      local.environments.gateway.RELAYPAGE_URL == output.url && local.environments.gateway.RELAYPAGE_EDGE == "true" &&
      length(aws_route53_record.viewer) == 2 && alltrue([for r in aws_route53_record.viewer : r.name == var.custom_domain && !r.allow_overwrite]) &&
      one(aws_cloudfront_distribution.viewer[0].aliases) == var.custom_domain &&
      one(aws_cloudfront_distribution.viewer[0].origin).domain_name == "viewer.example.org" &&
      one(one(aws_cloudfront_distribution.viewer[0].origin).custom_header).value == "1" &&
      data.aws_cloudfront_cache_policy.disabled[0].name == "Managed-CachingDisabled" &&
      data.aws_cloudfront_origin_request_policy.gateway[0].name == "Managed-AllViewerExceptHostHeader" &&
      alltrue([for r in aws_cloudfront_distribution.viewer[0].custom_error_response : r.error_caching_min_ttl == 0])
    )
    error_message = "DNS, viewer, MCP and callback must agree without shared caching."
  }
}

run "reject_url_as_hostname" {
  command = plan
  variables {
    custom_domain              = "https://*.example.org/path"
    cloudfront_certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/00000000-0000-0000-0000-000000000000"
  }
  expect_failures = [var.custom_domain]
}

run "reject_missing_certificate" {
  command = plan
  variables { custom_domain = "share.example.org" }
  expect_failures = [var.cloudfront_certificate_arn]
}

run "reject_wrong_zone" {
  command = plan
  variables {
    custom_domain              = "unrelatedexample.org"
    cloudfront_certificate_arn = "arn:aws:acm:us-east-1:000000000000:certificate/00000000-0000-0000-0000-000000000000"
    route53_zone_name          = "example.org"
  }
  expect_failures = [var.route53_zone_name]
}
