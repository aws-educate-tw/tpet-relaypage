resource "aws_iam_role" "function" {
  for_each = toset(local.function_names)
  name     = "${local.name}-${var.aws_region}-${each.key}"

  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "lambda.amazonaws.com" }
      Action    = "sts:AssumeRole"
    }]
  })
}

resource "aws_iam_role_policy" "logs" {
  # Include the optional tools role and scope its writes to its own log group.
  for_each = aws_iam_role.function
  name     = "write-own-logs"
  role     = each.value.id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = ["logs:CreateLogStream", "logs:PutLogEvents"]
      Resource = "${aws_cloudwatch_log_group.function[each.key].arn}:*"
    }]
  })
}

resource "aws_iam_role_policy" "gateway" {
  name   = "publish-and-view"
  role   = aws_iam_role.function["gateway"].id
  policy = local.publish_content_policy
}

locals {
  publish_content_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        # HEAD on a missing key returns 404 only with ListBucket.
        Effect   = "Allow"
        Action   = "s3:ListBucket"
        Resource = aws_s3_bucket.content.arn
      },
      {
        Effect   = "Allow"
        Action   = ["s3:GetObject", "s3:PutObject"]
        Resource = ["${aws_s3_bucket.content.arn}/stage/*", "${aws_s3_bucket.content.arn}/live/*"]
      },
      {
        Effect   = "Allow"
        Action   = "s3:DeleteObject"
        Resource = "${aws_s3_bucket.content.arn}/stage/*"
      }
    ]
  })
}

resource "aws_iam_role_policy" "tools_content" {
  count  = var.agentcore == null ? 0 : 1
  name   = "publish-content"
  role   = aws_iam_role.function["tools"].id
  policy = local.publish_content_policy
}

resource "aws_iam_role_policy" "gateway_catalog" {
  count = var.agentcore == null ? 0 : 1
  name  = "read-artifact-state"
  role  = aws_iam_role.function["gateway"].id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = "dynamodb:GetItem"
      Resource = aws_dynamodb_table.catalog[0].arn
    }]
  })
}

resource "aws_iam_role_policy" "cleanup_catalog" {
  count = var.agentcore == null ? 0 : 1
  name  = "retire-catalog-items"
  role  = aws_iam_role.function["cleanup"].id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = ["dynamodb:GetItem", "dynamodb:PutItem"]
        Resource = aws_dynamodb_table.catalog[0].arn
      },
      {
        Effect   = "Allow"
        Action   = "dynamodb:Query"
        Resource = "${aws_dynamodb_table.catalog[0].arn}/index/due"
      }
    ]
  })
}

resource "aws_iam_role_policy" "tools_catalog" {
  count = var.agentcore == null ? 0 : 1
  name  = "manage-catalog-and-record-receipts"
  role  = aws_iam_role.function["tools"].id
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = ["dynamodb:GetItem", "dynamodb:PutItem", "dynamodb:Scan"]
        Resource = aws_dynamodb_table.catalog[0].arn
      },
      {
        Effect   = "Allow"
        Action   = "dynamodb:Query"
        Resource = "${aws_dynamodb_table.catalog[0].arn}/index/owner-created"
      },
      {
        Effect   = "Allow"
        Action   = "dynamodb:PutItem"
        Resource = aws_dynamodb_table.receipts[0].arn
      }
    ]
  })
}

resource "aws_iam_role_policy" "cleanup" {
  name = "retire-expired-objects"
  role = aws_iam_role.function["cleanup"].id

  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect    = "Allow"
        Action    = "s3:ListBucket"
        Resource  = aws_s3_bucket.content.arn
        Condition = { StringEquals = { "s3:prefix" = "live/" } }
      },
      {
        Effect   = "Allow"
        Action   = "s3:GetObject"
        Resource = "${aws_s3_bucket.content.arn}/live/*"
      },
      {
        Effect   = "Allow"
        Action   = "s3:PutObject"
        Resource = "${aws_s3_bucket.content.arn}/archive/*"
      },
      {
        Effect   = "Allow"
        Action   = "s3:DeleteObject"
        Resource = ["${aws_s3_bucket.content.arn}/live/*", "${aws_s3_bucket.content.arn}/stage/*"]
      }
    ]
  })
}
