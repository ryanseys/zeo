# A stored translation with an interpolation.
require "i18n"
I18n.backend.store_translations(:en, { a: "b %{x}" })
p I18n.t(:a, x: 1)
__END__
"b 1"
