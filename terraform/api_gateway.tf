resource "aws_apigatewayv2_api" "viewer" {
  name          = local.name
  protocol_type = "HTTP"
}

resource "aws_apigatewayv2_integration" "gateway" {
  api_id                 = aws_apigatewayv2_api.viewer.id
  integration_type       = "AWS_PROXY"
  integration_uri        = module.function["gateway"].lambda_function_invoke_arn
  payload_format_version = "2.0"
  timeout_milliseconds   = 29000

  depends_on = [aws_lambda_permission.gateway_image]
}

resource "aws_apigatewayv2_route" "gateway" {
  api_id    = aws_apigatewayv2_api.viewer.id
  route_key = "$default"
  target    = "integrations/${aws_apigatewayv2_integration.gateway.id}"
}

resource "aws_apigatewayv2_route" "media" {
  api_id    = aws_apigatewayv2_api.viewer.id
  route_key = "GET /media/{id}"
  target    = "integrations/${aws_apigatewayv2_integration.gateway.id}"
}

resource "aws_apigatewayv2_stage" "default" {
  api_id      = aws_apigatewayv2_api.viewer.id
  name        = "$default"
  auto_deploy = true

  default_route_settings {
    throttling_rate_limit  = 10
    throttling_burst_limit = 20
  }

  route_settings {
    route_key              = aws_apigatewayv2_route.media.route_key
    throttling_rate_limit  = var.media_throttle.rate
    throttling_burst_limit = var.media_throttle.burst
  }

  depends_on = [aws_apigatewayv2_route.gateway, aws_lambda_permission.gateway_image]
}
