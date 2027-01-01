output "url" {
  description = "Viewer origin and base URL for the MCP client."
  value       = aws_apigatewayv2_api.viewer.api_endpoint
}

output "callback_url" {
  description = "Register this exact redirect URI with the Cognito app client."
  value       = "${aws_apigatewayv2_api.viewer.api_endpoint}/callback"
}

output "bucket" {
  description = "Private bucket for operator recovery."
  value       = aws_s3_bucket.content.id
}

output "cleanup_function" {
  description = "Name of the scheduled retention function."
  value       = module.function["cleanup"].lambda_function_name
}
