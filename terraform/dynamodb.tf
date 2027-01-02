resource "aws_dynamodb_table" "catalog" {
  count                       = var.agentcore == null ? 0 : 1
  name                        = "${local.name}-catalog"
  billing_mode                = "PAY_PER_REQUEST"
  hash_key                    = "id"
  deletion_protection_enabled = true

  dynamic "attribute" {
    for_each = { id = "S", owner = "S", created = "N", queue = "S", due = "N" }
    content {
      name = attribute.key
      type = attribute.value
    }
  }

  global_secondary_index {
    name            = "owner-created"
    projection_type = "KEYS_ONLY"
    key_schema {
      attribute_name = "owner"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "created"
      key_type       = "RANGE"
    }
  }
  global_secondary_index {
    name            = "due"
    projection_type = "KEYS_ONLY"
    key_schema {
      attribute_name = "queue"
      key_type       = "HASH"
    }
    key_schema {
      attribute_name = "due"
      key_type       = "RANGE"
    }
  }
  ttl {
    attribute_name = "ttl"
    enabled        = true
  }
}

resource "aws_dynamodb_table" "receipts" {
  count        = var.agentcore == null ? 0 : 1
  name         = "${local.name}-receipts"
  billing_mode = "PAY_PER_REQUEST"
  hash_key     = "id"
  attribute {
    name = "id"
    type = "S"
  }
  ttl {
    attribute_name = "ttl"
    enabled        = true
  }
}
