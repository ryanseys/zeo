# A trailing Hash argument stays positional for a lambda, a proc and a singleton
# method that take `**opts`. zeo hands it over as the keywords, as a plain `def`
# no longer does. A block's `yield k: v` has to mark its Hash first.
sees = ->(*args, **opts) { [args, opts] }
h = {k: 2}
p sees.call(1, h), sees.(1, {k: 2}), sees.send(:call, 1, h), sees.public_send(:call, h)
def m(*args, **opts) = [args, opts]
p m(1, h), send(:m, 1, h), method(:m).call(1, h)
o = Object.new
def o.call(*args, **opts) = [args, opts]
p o.send(:call, 1, h)
pr = proc { |*args, **opts| [args, opts] }
p pr.call(1, h), [[1, h]].map(&sees) , [h].map(&sees)
__END__
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[{k: 2}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[[[1, {k: 2}]], {}]]
[[[{k: 2}], {}]]
