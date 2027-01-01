output "url" {
  description = "Viewer origin and base URL for the MCP client."
  value       = local.viewer_origin
}

output "callback_url" {
  description = "Register this exact redirect URI with the Cognito app client."
  value       = "${local.viewer_origin}/callback"
}

output "bucket" {
  description = "Private bucket for operator recovery."
  value       = aws_s3_bucket.content.id
}

output "cleanup_function" {
  description = "Name of the scheduled retention function."
  value       = module.function["cleanup"].lambda_function_name
}

output "cloudfront_domain_name" {
  description = "Target for external DNS. Readers use the custom hostname."
  value       = one(aws_cloudfront_distribution.viewer[*].domain_name)
}
