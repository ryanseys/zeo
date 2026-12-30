# An amount in a currency.
require "money"
Money.locale_backend = nil
Money.rounding_mode = BigDecimal::ROUND_HALF_UP
p Money.new(100, "USD").to_s
__END__
"1.00"
