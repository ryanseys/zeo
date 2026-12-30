# A generated name, from a fixed seed.
require "faker"
Faker::Config.random = Random.new(1)
p Faker::Name.name
__END__
"Otha Kemmer"
