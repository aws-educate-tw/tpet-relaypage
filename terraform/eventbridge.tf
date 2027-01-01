resource "aws_cloudwatch_event_rule" "cleanup" {
  name                = "${local.name}-cleanup"
  description         = "Retire expired publications from private object storage."
  schedule_expression = "rate(1 hour)"
}

resource "aws_cloudwatch_event_target" "cleanup" {
  rule      = aws_cloudwatch_event_rule.cleanup.name
  target_id = "cleanup"
  arn       = aws_lambda_function.cleanup.arn

  depends_on = [aws_lambda_permission.cleanup]
}
