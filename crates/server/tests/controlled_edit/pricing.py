from decimal import Decimal, ROUND_HALF_EVEN


def line_cents(price: str, quantity: int) -> int:
    cents = Decimal(price) * 100
    return int(cents.to_integral_value(rounding=ROUND_HALF_EVEN)) * quantity
