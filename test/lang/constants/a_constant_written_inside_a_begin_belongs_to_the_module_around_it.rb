# `NAME = value` always writes to the innermost class or module, however deep
# the statement stands, even when a scope further out has that name. A read
# goes on to the outer scopes only when the module has none of its own, and
# `NAME ||= value` counts an outer one as set.

A = B = C = D = E = F = 1

module Deep
  begin
    A = 2
  rescue StandardError
    A = 3
  end
  [4].each { |n| B = n }
  begin
    C, own = 5, 6
  ensure
    own
  end
  D = 7 if ARGV.size > 100
  begin
    E ||= 8
  end
  F ||= 9
  G ||= F
  p [A, B, C, D, E, F, G]

  class Inner
    A ||= 10
    H ||= 11
    p [A, B, C, H]
  end
end

p [A, B, C, D, E, F]
p Deep.constants.sort
p Deep::Inner.constants(false)

__END__
[2, 4, 5, 1, 1, 1, 1]
[2, 4, 5, 11]
[1, 1, 1, 1, 1, 1]
[:A, :B, :C, :G, :Inner]
[:H]
