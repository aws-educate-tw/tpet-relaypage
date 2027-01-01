terraform {
  required_version = "= 1.16.0"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "= 6.73.0"
    }
  }
}

provider "aws" {
  region = var.aws_region

  default_tags {
    tags = {
      Project     = "TPET Relaypage"
      Service     = "relaypage"
      Environment = var.environment
      Repository  = "aws-educate-tw/tpet-relaypage"
      ManagedBy   = "terraform"
    }
  }
}

locals {
  name = "relaypage-${var.environment}"
}
