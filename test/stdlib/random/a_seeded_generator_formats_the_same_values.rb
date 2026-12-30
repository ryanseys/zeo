# A real generator's `random_number` draws from its own stream, and
# `alphanumeric` reads several characters off each number it draws, so a seed
# decides every answer.
require "random/formatter"

r = Random.new(7)
p r.random_number(1000), r.random_number(3.5), r.random_number(10**30), r.random_number(3..9)
p r.random_number(-4), r.random_number(0), r.random_number(nil), r.random_number
p Random.new(7).rand(2**64), Random.new(7).rand(2**96 + 1)
p Random.new(3).alphanumeric(23), Random.new(3).alphanumeric(9, chars: %w[a b c])
p Random.new(1).uuid, Random.new(1).hex(4)

# `Random` itself has the same methods.
Random.srand(5)
a = Random.random_number(1000)
Random.srand(5)
p a == Random.rand(1000)
p Random.uuid.size, Random.hex(3).size
p Random.is_a?(Random::Formatter), Random.singleton_class.include?(Random::Formatter)
p Random.singleton_methods.include?(:uuid), Random.singleton_methods.include?(:gen_random)
p Class.new(Random).random_number(1)

__END__
175
0.7956867793926281
510103332417883247179799528343
7
0.30801276518773935
0.26387083903789865
0.08674342983999195
0.4193722104164882
1407639518939636932
24403285569992396295189105175
"EXbvOuHiiUtIFf85l9IaijJ"
"bbbbaabcc"
"25f4c16a-eb80-47ff-8c2f-67b84814bcee"
"25f4c16a"
true
36
6
true
true
true
false
0
