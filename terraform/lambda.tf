resource "aws_lambda_function" "gateway" {
  function_name    = "${local.name}-gateway"
  role             = aws_iam_role.function["gateway"].arn
  filename         = var.lambda_zip
  source_code_hash = filebase64sha256(var.lambda_zip)
  runtime          = "provided.al2023"
  handler          = "bootstrap"
  architectures    = ["arm64"]
  memory_size      = 512
  timeout          = 25

  environment {
    variables = merge({
      RELAYPAGE_BUCKET         = aws_s3_bucket.content.id
      RELAYPAGE_URL            = aws_apigatewayv2_api.viewer.api_endpoint
      RELAYPAGE_ISSUER         = var.issuer
      RELAYPAGE_COGNITO_DOMAIN = var.cognito_domain
      RELAYPAGE_CLIENT_ID      = var.client_id
      RELAYPAGE_PUBLISHERS     = jsonencode(var.publishers)
      RELAYPAGE_PUBLIC_ENABLED = tostring(var.public_enabled)
    }, var.group == "" ? {} : { RELAYPAGE_GROUP = var.group })
  }

  depends_on = [aws_iam_role_policy.logs, aws_iam_role_policy.gateway, aws_s3_bucket_policy.tls]
}

resource "aws_lambda_function" "cleanup" {
  function_name    = "${local.name}-cleanup"
  role             = aws_iam_role.function["cleanup"].arn
  filename         = var.lambda_zip
  source_code_hash = filebase64sha256(var.lambda_zip)
  runtime          = "provided.al2023"
  handler          = "bootstrap"
  architectures    = ["arm64"]
  memory_size      = 512
  timeout          = 300

  environment {
    variables = {
      RELAYPAGE_BUCKET  = aws_s3_bucket.content.id
      RELAYPAGE_CLEANUP = "true"
    }
  }

  depends_on = [aws_iam_role_policy.logs, aws_iam_role_policy.cleanup]
}

resource "aws_lambda_permission" "gateway" {
  statement_id  = "InvokeFromHttpApi"
  action        = "lambda:InvokeFunction"
  function_name = aws_lambda_function.gateway.function_name
  principal     = "apigateway.amazonaws.com"
  source_arn    = "${aws_apigatewayv2_api.viewer.execution_arn}/*"
}

resource "aws_lambda_permission" "cleanup" {
  statement_id  = "InvokeFromSchedule"
  action        = "lambda:InvokeFunction"
  function_name = aws_lambda_function.cleanup.function_name
  principal     = "events.amazonaws.com"
  source_arn    = aws_cloudwatch_event_rule.cleanup.arn
}
