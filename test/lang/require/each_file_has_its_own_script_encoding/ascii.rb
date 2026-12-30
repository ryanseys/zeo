# encoding: US-ASCII
# frozen_string_literal: true
module AsciiFile
  def self.report
    p __ENCODING__
    p ["plain", "\xFF", "\u3042", "a#{1}b"].map { |s| [s, s.encoding, s.frozen?] }
    p "plain".equal?("plain"), "\xFF".equal?("\xFF")
  end
end
