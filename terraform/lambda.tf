locals {
  tools_concurrency = try(var.agentcore.enabled, false) ? -1 : 0

  function_names = concat(["gateway", "cleanup"], var.agentcore == null ? [] : ["tools"])
  catalog_env    = var.agentcore == null ? {} : { RELAYPAGE_TABLE = aws_dynamodb_table.catalog[0].name }
  environments = {
    gateway = merge(
      local.catalog_env,
      {
        RELAYPAGE_BUCKET         = aws_s3_bucket.content.id
        RELAYPAGE_URL            = local.viewer_origin
        RELAYPAGE_ISSUER         = var.issuer
        RELAYPAGE_COGNITO_DOMAIN = var.cognito_domain
        RELAYPAGE_CLIENT_ID      = var.client_id
        RELAYPAGE_PUBLISHERS     = jsonencode(var.publishers)
        RELAYPAGE_PUBLIC_ENABLED = tostring(var.public_enabled)
      },
      var.group == "" ? {} : { RELAYPAGE_GROUP = var.group },
      var.custom_domain == null ? {} : { RELAYPAGE_EDGE = tostring(local.use_domain) }
    )
    cleanup = merge(local.catalog_env, {
      RELAYPAGE_BUCKET  = aws_s3_bucket.content.id
      RELAYPAGE_CLEANUP = "true"
    })
  }
  tools_env = var.agentcore == null ? {} : merge(local.catalog_env, {
    RELAYPAGE_BUCKET   = aws_s3_bucket.content.id
    RELAYPAGE_URL      = local.viewer_origin
    RELAYPAGE_RECEIPTS = aws_dynamodb_table.receipts[0].name
    RELAYPAGE_TOOLS = jsonencode({
      issuer         = var.issuer
      gateway_id     = var.agentcore.gateway_id
      workspace      = var.agentcore.workspace
      client_id      = var.agentcore.client_id
      agent          = var.agentcore.agent
      public_key     = var.agentcore.public_key
      admins         = var.agentcore.admins
      public_enabled = var.public_enabled && var.agentcore.public_enabled
    })
  })
}

module "function" {
  source   = "terraform-aws-modules/lambda/aws"
  version  = "8.13.4"
  for_each = { gateway = 25, cleanup = 300 }

  function_name           = "${local.name}-${each.key}-image"
  timeout                 = each.value
  memory_size             = 512
  environment_variables   = local.environments[each.key]
  architectures           = [local.architecture]
  package_type            = "Image"
  create_package          = false
  ignore_source_code_hash = true
  image_uri               = local.image_uri

  create_role                       = false
  lambda_role                       = aws_iam_role.function[each.key].arn
  use_existing_cloudwatch_log_group = true
  logging_log_group                 = aws_cloudwatch_log_group.function[each.key].name

  depends_on = [
    aws_iam_role_policy.logs, aws_iam_role_policy.gateway, aws_iam_role_policy.cleanup,
    aws_iam_role_policy.gateway_catalog, aws_iam_role_policy.cleanup_catalog,
    aws_s3_bucket_policy.tls, aws_ecr_repository_policy.runtime
  ]
}

module "tools" {
  source  = "terraform-aws-modules/lambda/aws"
  version = "8.13.4"
  count   = var.agentcore == null ? 0 : 1

  reserved_concurrent_executions = local.tools_concurrency

  function_name           = "${local.name}-tools-image"
  timeout                 = 30
  memory_size             = 512
  environment_variables   = local.tools_env
  architectures           = [local.architecture]
  package_type            = "Image"
  create_package          = false
  ignore_source_code_hash = true
  image_uri               = local.image_uri

  create_role                       = false
  lambda_role                       = aws_iam_role.function["tools"].arn
  use_existing_cloudwatch_log_group = true
  logging_log_group                 = aws_cloudwatch_log_group.function["tools"].name

  depends_on = [
    aws_iam_role_policy.logs, aws_iam_role_policy.tools_catalog, aws_iam_role_policy.tools_content,
    aws_s3_bucket_policy.tls, aws_ecr_repository_policy.runtime
  ]
}

resource "aws_lambda_permission" "gateway_image" {
  statement_id  = "InvokeFromHttpApi"
  action        = "lambda:InvokeFunction"
  function_name = module.function["gateway"].lambda_function_name
  principal     = "apigateway.amazonaws.com"
  source_arn    = "${aws_apigatewayv2_api.viewer.execution_arn}/*"

  lifecycle { create_before_destroy = true }
}

resource "aws_lambda_permission" "cleanup_image" {
  statement_id  = "InvokeFromSchedule"
  action        = "lambda:InvokeFunction"
  function_name = module.function["cleanup"].lambda_function_name
  principal     = "events.amazonaws.com"
  source_arn    = aws_cloudwatch_event_rule.cleanup.arn

  lifecycle { create_before_destroy = true }
}
